//! Scripted end-to-end scenario, compiled only with `--features selftest`.
//! Drives the real code paths (UI DOM events -> IPC, shortcut handling,
//! page events) and logs PASS/FAIL lines plus PNG captures of the webviews
//! to `$XB_SELFTEST_DIR` (default: current dir).
//!
//! Shortcuts are injected one level above the native hook: a virtual-key code
//! plus modifiers goes through `Shortcut::from_key` (the real mapping) and the
//! result through `App::handle`, exactly as `AcceleratorKeyPressed` does.
//!
//! Not covered here (needs a human / real input; tested by hand): physical key
//! presses reaching the native AcceleratorKeyPressed hook, dragging the window
//! by the strip, dragging the top edge to resize, live switching of the
//! system light/dark theme, Ctrl+F itself (the find bar is opened through the
//! Find API instead) and Ctrl+P (the print preview is never opened here).
//! Checks named after a key (zoom step, Esc in fullscreen) test the key's
//! mapping and the app's handling of it, not delivery of a physical key; a
//! page's Keyboard Lock is tested as an API only.
//!
//! Single instance is tested from inside (WM_COPYDATA to its own IPC window,
//! as a second process would send it) and once for real: the scenario starts
//! this same build again against its own profile with an address, and checks
//! that it hands over and exits before any window or test code. The second
//! start bringing the window to the front, the saved session coming back
//! after a restart or a killed process, a saved window place on an unplugged
//! monitor and the icon in the shell are checked by hand.

use crate::app::{App, UserEvent};
use crate::commands::{Mods, Shortcut, UiCommand, vk};
use crate::native::Proxy;
use crate::overlay::Mode;
use crate::page_tools::PageKey;
use crate::policy::{Event, LaunchCmd, Refused};
use crate::site_info::SiteCmd;
use crate::tabs::{GroupColor, Rest, TabId};
use crate::win::{Origin, WinId};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;
use tao::dpi::LogicalSize;
use wry::WebViewExtWindows;

static FAILS: AtomicU32 = AtomicU32::new(0);
static PASSES: AtomicU32 = AtomicU32::new(0);

/// PASS lines of a complete, passing run of every suite. Fewer means a check
/// was skipped (e.g. a script callback that never came). Update it, and the
/// `checks` of the suite the new check is in, with the checks. A unit test
/// keeps it the sum of the suites'.
const EXPECTED_CHECKS: u32 = 1269;

/// The last step: it closes the last tab and ends a full run.
const FINAL_STEP: u32 = 722;

/// A run of consecutive steps that starts from a state of its own and can run
/// alone (`XB_SELFTEST_SUITES`). Each begins right after a step that leaves
/// one tab and a window of 1200x800, with no overlay open (`policy` after
/// step 211, which leaves a second tab with the print preview that its first
/// step closes), and `enter` makes that state, with a page loaded, for a
/// suite that does not follow the one before it. The workflow reads these
/// lines with `sed` (one `Suite` per line, the format below, kept by a unit
/// test): `docs/development.md` "Suites".
#[derive(Debug)]
struct Suite {
    name: &'static str,
    first: u32,
    last: u32,
    /// Whether `enter` builds the overlay (its host window and its page)
    /// first. The steps of the suites without it never use it; in a full run
    /// it is built, at the earliest, by step 147.
    needs_overlay: bool,
    /// PASS lines of the suite's steps in a passing run.
    checks: u32,
}

/// In the order they run in a full run: together they cover steps 0 to
/// `FINAL_STEP` once.
const SUITES: &[Suite] = &[
    Suite { name: "navigation", first: 0, last: 20, needs_overlay: false, checks: 40 },
    Suite { name: "tabs", first: 21, last: 87, needs_overlay: false, checks: 190 },
    Suite { name: "page-tools", first: 88, last: 136, needs_overlay: false, checks: 90 },
    Suite { name: "session", first: 137, last: 144, needs_overlay: false, checks: 38 },
    Suite { name: "overlay", first: 145, last: 211, needs_overlay: true, checks: 136 },
    Suite { name: "policy", first: 212, last: 257, needs_overlay: true, checks: 71 },
    Suite { name: "extensions", first: 258, last: 318, needs_overlay: true, checks: 104 },
    Suite { name: "settings", first: 319, last: 376, needs_overlay: true, checks: 132 },
    Suite { name: "tab-search", first: 377, last: 399, needs_overlay: true, checks: 28 },
    Suite { name: "language", first: 400, last: 416, needs_overlay: true, checks: 25 },
    Suite { name: "downloads", first: 417, last: 421, needs_overlay: false, checks: 17 },
    Suite { name: "windows", first: 422, last: 448, needs_overlay: false, checks: 59 },
    Suite { name: "downloads-list", first: 449, last: 475, needs_overlay: false, checks: 39 },
    Suite { name: "private-window", first: 476, last: 495, needs_overlay: false, checks: 48 },
    Suite { name: "newtab", first: 496, last: 500, needs_overlay: false, checks: 8 },
    Suite { name: "popups", first: 501, last: 515, needs_overlay: false, checks: 28 },
    Suite { name: "tab-hit", first: 516, last: 517, needs_overlay: false, checks: 9 },
    Suite { name: "address-bar", first: 518, last: 535, needs_overlay: true, checks: 25 },
    Suite { name: "settings-tab", first: 536, last: 548, needs_overlay: true, checks: 20 },
    Suite { name: "tab-sleep", first: 549, last: 573, needs_overlay: true, checks: 20 },
    Suite { name: "close-zoom-save", first: 574, last: 607, needs_overlay: true, checks: 31 },
    Suite { name: "pip-screenshot", first: 608, last: 631, needs_overlay: true, checks: 15 },
    Suite { name: "reader-view", first: 632, last: 653, needs_overlay: true, checks: 23 },
    Suite { name: "signin-sites", first: 654, last: 669, needs_overlay: false, checks: 17 },
    Suite { name: "tab-groups", first: 670, last: 700, needs_overlay: true, checks: 33 },
    Suite { name: "recently-closed", first: 701, last: 722, needs_overlay: true, checks: 23 },
];

/// Not a step: puts the app in the state a suite starts from, before a suite
/// that does not follow the one before it in the table (and is not the one at
/// step 0, which starts from the start of the process).
const ENTER: u32 = 10_000;
/// Not a step: right after `ENTER`, waits (its gate) until that state is there.
const SETTLED: u32 = 10_001;
/// Not a step: ends a run whose last suite is not the final one (step
/// `FINAL_STEP` ends the others itself).
const FINISH: u32 = 10_002;
/// The waits before them: the window settles after `enter`; the last
/// callbacks of the final step come in before `finish_run` counts.
const ENTER_DELAY: u64 = 1000;
const SETTLED_DELAY: u64 = 300;
const FINISH_DELAY: u64 = 1500;

/// What one run does: the steps to ask for, each with the wait before it
/// (ms), and the PASS lines it must end with.
struct Plan {
    items: Vec<(u32, u64)>,
    expected: u32,
    /// The suites of `XB_SELFTEST_SUITES`, or none for a full run.
    chosen: Option<Vec<&'static str>>,
}

/// The suites `value` (the `XB_SELFTEST_SUITES` text: names, comma
/// separated, no spaces) names, in the order of `SUITES`. No value is every
/// suite. Anything else is an error: an empty value, a name that is not a
/// suite (case counts), a name twice.
fn parse_suites(value: Option<&str>) -> Result<Vec<&'static Suite>, String> {
    let known = || SUITES.iter().map(|s| s.name).collect::<Vec<_>>().join(", ");
    let Some(value) = value else { return Ok(SUITES.iter().collect()) };
    let mut taken = [false; SUITES.len()];
    for name in value.split(',') {
        let Some(i) = SUITES.iter().position(|s| s.name == name) else {
            let what = if name.is_empty() { "an empty name".to_string() } else { format!("{name:?}") };
            return Err(format!("XB_SELFTEST_SUITES names {what}, which is not a suite (suites: {})", known()));
        };
        if std::mem::replace(&mut taken[i], true) {
            return Err(format!("XB_SELFTEST_SUITES names {name:?} twice"));
        }
    }
    Ok(SUITES.iter().zip(taken).filter(|(_, t)| *t).map(|(s, _)| s).collect())
}

/// The steps of `suites` (from `parse_suites`): a suite that does not follow
/// the one before it in `SUITES` is entered first (so is the first of a run,
/// unless it is the one at step 0, which checks the state of the start), and a
/// run that does not end with the last suite is finished by hand. All suites
/// make today's run, step by step.
fn plan_for(suites: &[&'static Suite], chosen: bool) -> Plan {
    let mut items = Vec::new();
    let mut previous = None;
    for suite in suites {
        let at = SUITES.iter().position(|s| s.name == suite.name);
        let follows = previous.is_some() && previous.map(|p| p + 1) == at;
        if suite.first != 0 && !follows {
            items.extend([(ENTER, ENTER_DELAY), (SETTLED, SETTLED_DELAY)]);
        }
        items.extend((suite.first..=suite.last).map(|n| (n, DELAYS[n as usize])));
        previous = at;
    }
    if suites.last().is_none_or(|s| s.last != FINAL_STEP) {
        items.push((FINISH, FINISH_DELAY));
    }
    Plan {
        items,
        expected: if suites.len() == SUITES.len() { EXPECTED_CHECKS } else { suites.iter().map(|s| s.checks).sum() },
        chosen: chosen.then(|| suites.iter().map(|s| s.name).collect()),
    }
}

static PLAN: std::sync::OnceLock<Plan> = std::sync::OnceLock::new();

/// This run's plan: what `choose_suites` set, else the full run.
fn plan() -> &'static Plan {
    PLAN.get_or_init(|| plan_for(&parse_suites(None).unwrap_or_default(), false))
}

/// Reads `XB_SELFTEST_SUITES` (unset: every suite) once, before anything
/// starts. An error is for `startup_failed`: the run must not start on a
/// misspelt name and pass with fewer steps than its author thought.
pub fn choose_suites() -> Result<(), String> {
    let value = match std::env::var("XB_SELFTEST_SUITES") {
        Ok(v) => Some(v),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => return Err("XB_SELFTEST_SUITES is not text".into()),
    };
    let suites = parse_suites(value.as_deref())?;
    PLAN.set(plan_for(&suites, value.is_some())).map_err(|_| "the suites were chosen twice".to_string())
}

/// The self-test's folder, the same one `store::data_dir` puts the profile in.
fn dir() -> PathBuf {
    crate::store::selftest_dir()
}

/// Every run starts like a first start: no saved session or window place in
/// the self-test's own profile (`store::data_dir`), whatever the last run left.
pub fn prepare_profile(profile: Option<&std::path::Path>) {
    if reached_in_child("prepare-profile") {
        return;
    }
    let Some(profile) = profile else { return };
    for name in [
        "session.json",
        "window.json",
        "history.jsonl",
        "site-icons.json",
        "bookmarks.json",
        "settings.json",
        "extensions.json",
        "exit-clear.json",
        "update.json",
    ] {
        for suffix in ["", ".bak", ".tmp", ".bak.tmp", ".corrupt", ".bak.corrupt"] {
            let _ = std::fs::remove_file(profile.join(format!("{name}{suffix}")));
        }
    }
    for name in [crate::log::FILE_NAME, crate::log::OLD_NAME] {
        let _ = std::fs::remove_file(profile.join(name));
    }
    plant_extensions(profile);
}

/// When the run started (set in `start`): the zero of the `+s` prefix.
static LOG_START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Every line starts with the seconds since the run began (`+12.345s `), so
/// a slow step shows in the log. The last line, `DONE failures=N checks=M`,
/// keeps its text after the prefix.
fn log(line: &str) {
    let elapsed = LOG_START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64();
    let line = format!("+{elapsed:.3}s {line}");
    eprintln!("{line}");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir().join("selftest.log")) {
        let _ = writeln!(f, "{line}");
    }
}

/// A line for finding out why something happened (not a check).
pub fn trace(line: &str) {
    log(&format!("TRACE {line}"));
}

/// The most failed addresses `NAV_ERRORS` keeps.
const MAX_NAV_ERRORS: usize = 32;

/// Each failed main navigation's address and `WebErrorStatus`, the latest
/// per address, as `native::attach_error_page` saw them.
static NAV_ERRORS: std::sync::Mutex<Vec<(String, i32)>> = std::sync::Mutex::new(Vec::new());

/// Records why the navigation to `url` failed (called by the tab's
/// NavigationCompleted hook, before it fills the error page).
pub fn note_navigation_error(url: &str, status: i32) {
    let Ok(mut errors) = NAV_ERRORS.lock() else { return };
    errors.retain(|(u, _)| u != url);
    if errors.len() >= MAX_NAV_ERRORS {
        errors.remove(0);
    }
    errors.push((url.to_owned(), status));
    log(&format!("INFO navigation failed: {url} -> {} ({status})", status_name(status)));
}

/// The status recorded for `url`, if its navigation failed.
fn navigation_error(url: &str) -> Option<i32> {
    NAV_ERRORS.lock().ok()?.iter().find(|(u, _)| u == url).map(|(_, s)| *s)
}

/// `COREWEBVIEW2_WEB_ERROR_STATUS` as WebView2.h names it, for the log.
fn status_name(status: i32) -> &'static str {
    use crate::error_page::status as s;
    match status {
        s::UNKNOWN => "UNKNOWN",
        s::CERTIFICATE_COMMON_NAME_IS_INCORRECT => "CERTIFICATE_COMMON_NAME_IS_INCORRECT",
        s::CERTIFICATE_EXPIRED => "CERTIFICATE_EXPIRED",
        s::CLIENT_CERTIFICATE_CONTAINS_ERRORS => "CLIENT_CERTIFICATE_CONTAINS_ERRORS",
        s::CERTIFICATE_REVOKED => "CERTIFICATE_REVOKED",
        s::CERTIFICATE_IS_INVALID => "CERTIFICATE_IS_INVALID",
        s::SERVER_UNREACHABLE => "SERVER_UNREACHABLE",
        s::TIMEOUT => "TIMEOUT",
        s::ERROR_HTTP_INVALID_SERVER_RESPONSE => "ERROR_HTTP_INVALID_SERVER_RESPONSE",
        s::CONNECTION_ABORTED => "CONNECTION_ABORTED",
        s::CONNECTION_RESET => "CONNECTION_RESET",
        s::DISCONNECTED => "DISCONNECTED",
        s::CANNOT_CONNECT => "CANNOT_CONNECT",
        s::HOST_NAME_NOT_RESOLVED => "HOST_NAME_NOT_RESOLVED",
        s::OPERATION_CANCELED => "OPERATION_CANCELED",
        s::REDIRECT_FAILED => "REDIRECT_FAILED",
        s::UNEXPECTED_ERROR => "UNEXPECTED_ERROR",
        s::VALID_AUTHENTICATION_CREDENTIALS_REQUIRED => "VALID_AUTHENTICATION_CREDENTIALS_REQUIRED",
        s::VALID_PROXY_AUTHENTICATION_REQUIRED => "VALID_PROXY_AUTHENTICATION_REQUIRED",
        _ => "a status newer than this list",
    }
}

fn check(name: &str, ok: bool, detail: impl std::fmt::Display) {
    let counter = if ok { &PASSES } else { &FAILS };
    counter.fetch_add(1, Ordering::Relaxed);
    log(&format!(
        "{} {name}{}",
        if ok { "PASS" } else { "FAIL" },
        if ok { String::new() } else { format!(" -- {detail}") }
    ));
}

/// Delay before each step, in ms: how long the clock thread waits after the
/// step before. A step with a `gate` waits for the event its first check
/// expects (a load, a script's answer, a view drawn, a window or tab state, an
/// install settling, a download, a question shown), and its entry here is only
/// the short settle after that event, for what has no event of its own (the
/// other view's last paint, a focus move that WebView2 makes a moment later):
/// 300 where the gate is the state itself, 500 to 600 where it reads one
/// view and the step reads another (the overlay and the strip) or something
/// that must not change again. A few gated steps keep a longer settle, up to
/// 900 (steps 9, 38, 66, 138, 140, 225, 227, 251, 302 to 305, 310), because
/// what they check is that something stayed away after the event. Entries
/// above that are fixed waits, kept where nothing can be observed:
///
/// - nothing should happen (a refusal leaves no trace; the wait is the proof):
///   steps 42, 65, 224, 228, 268, 277, 281, 293, 299, 313, 333, 344, 669;
/// - focus moves that WebView2 makes on its own after a tab or page change:
///   steps 154, 275, 401;
/// - a time that is the point of the step (a notice's timeout, the answer
///   delay of a question, a debounce): steps 98, 124, 126 to 130, 317;
/// - an action whose answer is only logged or cannot be seen: steps 96, 133
///   to 135, and 340 (the site's data being gone shows nowhere);
/// - the step only acts, and what it acts on was waited for by the step
///   before.
///
/// A unit test keeps every gated step's entry short.
const DELAYS: &[u64] = &[
    1500, // 0 initial state
    300,  // 1 UI "+" button
    300,  // 2 address bar navigate (schemeless)
    300,  // 3 check page loaded, open second page in same tab
    300,  // 4 back
    300,  // 5 forward
    300,  // 6 pushState + hash
    300,  // 7 blocked schemes
    300,  // 8 untrusted IPC from content + script popup
    600,  // 9 load link page
    500,  // 10 click target=_blank (CDP mouse, user-initiated)
    300,  // 11 check new tab
    300,  // 12 cycle tabs
    500,  // 13 resize
    300,  // 14 check resize, capture
    500,  // 15 search
    300,  // 16 check search, start slow load
    300,  // 17 stop
    300,  // 18 check stop
    500,  // 19 close via UI x
    300,  // 20 shortcuts close down to 1 tab; window back to 1200x800
    300,  // 21 static UI facts (layout, chrome, theme); navigate to example.com
    300,  // 22 check load; CSP probe in UI + page; page theme; set reload marker
    300,  // 23 read CSP probe + marker setup
    300,  // 24 UI reload button
    300,  // 25 check reload; set marker again
    500,  // 26 Ctrl+R
    300,  // 27 check reload; navigate to example.org
    300,  // 28 check; Alt+Left
    300,  // 29 check back; Alt+Right
    300,  // 30 check forward; type in address bar + pushState
    300,  // 31 typed text survives; Escape
    500,  // 32 Escape restores URL; refused navigation with a page update right after
    300,  // 33 refused text kept; unfocus address; Ctrl+T twice
    300,  // 34 address focused; Ctrl+Shift+Tab / Ctrl+Tab cycle
    600,  // 35 Ctrl+L, then the page changes its URL
    300,  // 36 selection survives the URL change; AltGr ignored; close extras; load window.open page
    300,  // 37 click: window.open(file:)
    500,  // 38 check blocked; click: window.open(https:)
    300,  // 39 check new tab
    900,  // 40 load page with hostile title
    300,  // 41 title shown as text; UI navigate-away / window.open attempts
    1500, // 42 check; open 29 more tabs
    300,  // 43 tab strip at 1200px; shrink window
    500,  // 44 tab strip at 820px (UI needs a moment to see the new width); UI tab click
    500,  // 45 check switch; tab keys, tab strip at the minimum width; keyboard + middle-click close
    300,  // 46 check closes; Delete key on two inactive tabs (one repeated, one real)
    300,  // 47 check those; Delete key on the active tab
    300,  // 48 check it; scroll the list to its far end (still at the minimum width)
    300,  // 49 real click on the far tab
    300,  // 50 check far tab active; wheel over the list
    300,  // 51 check wheel scroll; close extras; window back to 1200x800
    300,  // 52 check closed down; click UI maximize
    300,  // 53 check maximized; click UI restore
    300,  // 54 check restored; double-click strip
    300,  // 55 check maximized; restore
    300,  // 56 check restored; click UI minimize
    300,  // 57 check minimized; restore window
    300,  // 58 check restored; minimum window size
    300,  // 59 chrome at minimum size; window back to 1200x800
    700,  // 60 window title of a blank tab; fresh tab plays audio without a gesture
    300,  // 61 check autoplay refused; window.open (script, gesture)
    300,  // 62 check popup; window title follows tab switch; page renames itself
    300,  // 63 check title; popup calls window.close()
    300,  // 64 check tab closed cleanly; address bar to http://xb.ui/
    1500, // 65 check refused; page frames / navigates to xb.ui itself
    900,  // 66 check refused; crash a content renderer
    300,  // 67 check tab survives (a busy machine can take >1.5 s to report the crash); crash the UI renderer
    300,  // 68 check UI reloaded and re-rendered; close extras
    600,  // 69 four tabs; Ctrl+1/3/8/9; last tab loads a page
    300,  // 70 check load; page icon; Ctrl+Shift+PgUp/PgDn; UI move message
    300,  // 71 check moves, favicon in state and UI; measure drag points
    300,  // 72 real drag of a tab in the UI
    300,  // 73 check drag; 820 px window, two more tabs (narrow, the icon tab inactive)
    500,  // 74 measure a drag that starts on the icon tab's icon
    300,  // 75 real drag from the icon
    300,  // 76 check it moved; measure a drag to cancel
    300,  // 77 real drag, held
    300,  // 78 check it is being dragged; Escape, then the release
    300,  // 79 check order kept; close the two tabs; the icon tab loads a page without an icon
    300,  // 80 check its icon is gone; close that tab, Ctrl+Shift+T reopens it
    300,  // 81 check restored URL; load link page
    300,  // 82 Ctrl+click a link
    300,  // 83 check background tab; middle-click a link
    300,  // 84 check background tab; input window notifies the host; load audio page; mute
    300,  // 85 check muted; click starts a tone
    300,  // 86 check audio indicator; 30 tabs at the minimum width
    500,  // 87 check the playing tab is marked there (inactive, then active); close extras
    300,  // 88 page tools: find/print/F12 keys, settings; navigate to example.com
    300,  // 89 check load; Keyboard Lock probe; Ctrl+=
    300,  // 90 check one zoom step and the indicator; Keyboard Lock result; same-origin second tab
    300,  // 91 zoom scope (per tab?); indicator follows tabs; navigate to example.org
    300,  // 92 zoom after a cross-origin navigation; Ctrl+0
    300,  // 93 check reset and hidden indicator; Ctrl+NumPad-
    300,  // 94 check zoom out; click the indicator
    300,  // 95 check reset by indicator; CDP Ctrl+wheel
    900,  // 96 note wheel; Ctrl+0; F11
    1500, // 97 check F11 covers the screen, the notice over it
    2600, // 98 check the notice timed out; Esc
    1500, // 99 check restored; maximize
    1000, // 100 check maximized; F11
    1500, // 101 check fullscreen from maximized, notice again; F11
    1500, // 102 check maximized again; restore; navigate to example.com
    3500, // 103 check 1200x800; write the requestFullscreen page
    1000, // 104 CDP click requestFullscreen
    1500, // 105 check element fullscreen and the site notice; Esc
    900,  // 106 check restored, no pop-up on the way out; second tab; back to a fresh page
    3500, // 107 write the requestFullscreen page
    1000, // 108 CDP click requestFullscreen again
    1500, // 109 check fullscreen, notice again; other tab fails; tab switch ends it
    1500, // 110 check restored, old tab left fullscreen; a fresh page
    3500, // 111 write the requestFullscreen page
    1000, // 112 CDP click requestFullscreen a third time
    1500, // 113 check fullscreen; this tab's renderer fails
    1500, // 114 check restored; F11
    1500, // 115 tab switch keeps F11 and the notice; F11 off
    1500, // 116 check restored; F11
    1500, // 117 Ctrl+L leaves fullscreen
    1500, // 118 check restored, address focused
    600,  // 119 F11
    1500, // 120 Ctrl+T leaves fullscreen
    1500, // 121 check restored, address focused; close the new tab
    600,  // 122 F11
    800,  // 123 focus the UI webview (the notice band) while the notice is up
    3300, // 124 check the timeout gave the page its keys back
    600,  // 125 F11 off
    600,  // 126 F11 (first entry)
    500,  // 127 F11 off
    500,  // 128 F11 (second entry, ~1 s after the first)
    3000, // 129 check the first entry's timer left the notice up
    1000, // 130 check the second deadline took it down; F11 off
    1500, // 131 open the find bar (Find API)
    1500, // 132 check matches and bar; move the window
    900,  // 133 note bar after move; tab switch
    900,  // 134 note bar on the other tab; switch back
    900,  // 135 note bar back on the tab; stop find
    900,  // 136 check bar closed; close extras
    900,  // 137 save session + window, check files; IPC: a web URL
    900,  // 138 check IPC tab; minimize; IPC: empty payload
    300,  // 139 check window shown; IPC: malformed / non-web payloads
    900,  // 140 check nothing opened; debounced save; restore a prepared session
    300,  // 141 check restored tabs, lazy views, zoom, titles; next tab
    300,  // 142 check the lazy tab loaded; close extras
    900,  // 143 start a second process with an address
    300,  // 144 check it handed over and exited, tab opened; close extras
    900,  // 145 history: visit https://example.com/?h=1
    300,  // 146 visit ?h=2
    300,  // 147 check visits recorded, on disk, bad lines skipped; type a prefix
    600,  // 148 check suggestions (first overlay show), focus stays; ↓
    600,  // 149 check ↓ filled the address; Enter
    300,  // 150 check Enter navigated, list closed; type
    600,  // 151 Esc
    600,  // 152 check Esc closed it; type
    600,  // 153 Ctrl+T closes it; close the tab
    900,  // 154 type
    600,  // 155 navigation closes it
    300,  // 156 type
    600,  // 157 resize
    600,  // 158 check the resize closed it; size back; F11
    600,  // 159 Ctrl+H (leaves F11)
    600,  // 160 check the history list; delete one
    300,  // 161 check delete one; set a cookie; delete all
    300,  // 162 check delete all, cookie set; clear browsing data
    300,  // 163 check cleared; Esc; reload the page
    300,  // 164 check closed, cookie gone
    300,  // 165 bookmarks: star state, Ctrl+D adds (editor opens)
    600,  // 166 editor shown, star filled; rename + Enter
    300,  // 167 rename on disk; Ctrl+D again
    600,  // 168 Remove focused; remove
    300,  // 169 removed, star empty; star click
    600,  // 170 star adds + editor under the star; Esc
    300,  // 171 Esc closed; Ctrl+Shift+O
    600,  // 172 list; filter
    600,  // 173 filter; Ctrl+click
    300,  // 174 new tab; reopen list
    600,  // 175 unfiltered; filter by title
    600,  // 176 filter; click row
    300,  // 177 opened in the tab; reopen list
    600,  // 178 delete a row
    600,  // 179 deleted, on disk; Esc
    300,  // 180 closed; type for suggestions
    600,  // 181 check the marked suggestion; Esc
    300,  // 182 closed; hostile file; Ctrl+D, then the page tries bm-* IPC
    600,  // 183 content page could not reach it; Esc
    600,  // 184 serve the file; Alt+F
    600,  // 185 check the menu, focus; Down
    600,  // 186 check Down; Up twice
    600,  // 187 check wrap; Esc
    600,  // 188 check Esc, focus; Alt+E
    600,  // 189 check Alt+E; zoom in
    600,  // 190 check zoom; zoom reset
    300,  // 191 check reset; Find
    300,  // 192 check Find; the menu button
    600,  // 193 check the button; History
    600,  // 194 check History; Esc
    300,  // 195 check closed; Alt+F
    600,  // 196 check the menu; Bookmarks
    600,  // 197 check the hook; Alt+F
    600,  // 198 check the menu; Settings
    600,  // 199 check the page; change the settings
    300,  // 200 check the changes; content IPC
    900,  // 201 check IPC ignored; Esc; Ctrl+T
    300,  // 202 check closed, new tab; download
    300,  // 203 check the download; Ctrl+J
    300,  // 204 check open; Ctrl+J
    300,  // 205 check closed; menu Downloads
    300,  // 206 check open; Ctrl+J
    300,  // 207 check closed; open Settings
    600,  // 208 defaults back; clear data
    300,  // 209 check; hostile file; Esc
    300,  // 210 check closed; Print
    300,  // 211 check Print; ShowPrintUI
    900,  // 212 close the menu block's tab; policy: recording launcher; open an http page served here
    300,  // 213 check this machine has no mark; open a public http page
    300,  // 214 check "not secure"; open an https page
    300,  // 215 check the lock; ask permission states; put a mailto link on the page
    300,  // 216 check permissions still ask; click the link (a user gesture)
    600,  // 217 check the question; a wrong answer; "open" with nothing waiting
    300,  // 218 check nothing opened; click again
    600,  // 219 the question again; answer "cancel"
    300,  // 220 check nothing opened; click again
    300,  // 221 answer "open"
    300,  // 222 check the recorder got it once; ask and answer "open" at once
    300,  // 223 the strip's page answers "open"
    500,  // 224 check it was not heard; "open" with a launcher that fails
    600,  // 225 check the question says so; a tab switch closes it; blank tab has no mark
    900,  // 226 a page opens mailto by itself (no gesture)
    500,  // 227 check it was dropped unseen; navigate to a file: address
    1000, // 228 check the file never loaded; a certificate error on example.com
    300,  // 229 check the certificate mark; another host
    300,  // 230 check that host is clean; an address with a Unicode host
    500,  // 231 check the address box shows it in ASCII; a page to crash
    300,  // 232 crash its renderer
    300,  // 233 check the crashed mark (a busy machine can take >1.5 s to report the crash); reload with its button
    500,  // 234 check the page is back
    300,  // 235 crash again
    300,  // 236 reload with Ctrl+R (the crash mark can come late, as at step 233)
    500,  // 237 check the page is back
    300,  // 238 crash a third time
    300,  // 239 go to an address that cannot load (the crash mark can come late, as at step 233)
    500,  // 240 check the crashed mark went with the navigation
    900,  // 241 error page: a page on example.org first
    300,  // 242 check it; an address that cannot load
    300,  // 243 check Taser's error page, no lock, address kept
    300,  // 244 check the tab title; click "Try again"
    300,  // 245 check it reloaded in the same entry; Alt+Left
    300,  // 246 check back on the page before; Alt+Right
    300,  // 247 check forward on the error page again
    900,  // 248 v0.2 fixes: a page on example.org
    300,  // 249 Ctrl+H
    600,  // 250 a jump within the page
    600,  // 251 check the history list stayed up; Esc
    300,  // 252 Ctrl+D: bookmark and editor
    600,  // 253 press and click the star
    300,  // 254 check the editor closed; too many certificate errors
    900,  // 255 the launch question
    600,  // 256 click the ⋮ button from the strip
    600,  // 257 check the menu has the keyboard; Esc
    300,  // 258 extensions: the start's reconcile; UI profile; add v1.1
    300,  // 259 check (a) the id; load the ad page
    300,  // 260 check (b) the block and (c) the UI; disable
    300,  // 261 check disabled; load the ad page
    300,  // 262 check (d) it loads; enable
    300,  // 263 check enabled; load the ad page
    300,  // 264 check (d) blocked again; click ⋮
    600,  // 265 check the menu; Extensions
    600,  // 266 check the page and the button; switch off
    600,  // 267 check off; a disabled extension's page in the tab
    1000, // 268 check refused; switch on
    600,  // 269 check on; Options
    300,  // 270 check the options tab
    600,  // 271 close the options tab; a web page under it; the strip's button
    600,  // 272 check its list; pick the popup
    600,  // 273 check the popup and its tabs.query; window.close()
    600,  // 274 check closed; tab switch
    1500, // 275 the popup again; a frame in it
    300,  // 276 check the frame; click its mail link
    1000, // 277 check the launch refused; window move
    300,  // 278 check closed by the move; the page; Remove
    600,  // 279 check the question; Esc; Remove, yes
    500,  // 280 check (e) removed; typed address refused; the UI and overlay try an extension page
    1000, // 281 check those refused; an extension Taser did not install
    300,  // 282 WebView2 lists it: the reconcile
    300,  // 283 check it is off; the page
    600,  // 284 check its row; switch on
    300,  // 285 check on, not recorded; Remove, yes
    300,  // 286 check removed
    600,  // 287 first-run uBOL: offline at the start; a next start, busy
    300,  // 288 check busy waits; another install finishes
    300,  // 289 check done; a start after it; remove uBOL
    300,  // 290 check user_removed; a start after it; load an ordinary page
    300,  // 291 Web Store: add the extension again
    300,  // 292 check the store button is off; the page goes to the sentinel
    900,  // 293 check it was refused; open the remove question
    600,  // 294 check the question; answer "no"
    300,  // 295 check it closed
    300,  // 296 store updates: install 1.0 from the fake store
    300,  // 297 check it; turn it off
    300,  // 298 check it is off; the check offers 1.1
    1500, // 299 check nothing was asked; turn it on
    300,  // 300 check it is on; the check offers 1.1, from the page's button
    300,  // 301 check 1.1 is in and the page; the check offers 1.1 again
    900,  // 302 check the old folder is gone and nothing was fetched; a bad hash
    900,  // 303 check nothing changed; the bad 1.2 again
    900,  // 304 check it was not fetched; in front; open the menu; 1.3 wants more
    600,  // 305 check no question over the menu; Escape
    300,  // 306 check the menu closed; 1.3 again
    600,  // 307 check the question lists only the new; answer "no"
    300,  // 308 check 1.1 stays; in the background; 1.3 again
    500,  // 309 check no question in the background; open the remove question; 1.4
    900,  // 310 check 1.4 waits; answer "no"
    300,  // 311 check 1.4 is in; a timer tick, last check long ago
    500,  // 312 check the tick checked; another tick
    900,  // 313 check it asked nothing; the page open, its button: 1.5 wants more
    300,  // 314 check the question is over the page; answer "no"
    600,  // 315 check the page is back and 1.4 stays; the timer finds 1.5 too
    300,  // 316 check the question is over the page
    900,  // 317 answer "Update"
    600,  // 318 check the install error is on the page; close it
    600,  // 319 new tab page: Ctrl+T
    300,  // 320 check the page; search for an address from its box
    300,  // 321 check it went (a real example.com response); set a home address on the settings page
    600,  // 322 check it took; a script address, with Enter
    600,  // 323 check it was refused; the home button
    300,  // 324 check it went home; reset the home address
    300,  // 325 check it reset; the home button
    300,  // 326 check the new tab page lists the visited sites
    900,  // 327 privacy: a loopback page with tracking parameters
    300,  // 328 check stripped, not upgraded, GPC; a page's own link
    300,  // 329 check it was stripped too; a public http address
    300,  // 330 check https was tried and the page offers http; take it
    300,  // 331 check http opened; the same host again
    300,  // 332 check it is remembered; the sentinel from a plain page
    1500, // 333 check it was refused; open the settings
    600,  // 334 check the switches; turn all three off
    300,  // 335 check them saved; the loopback page again
    300,  // 336 check nothing stripped and no GPC
    300,  // 337 site info: store data on the loopback page; open the panel
    600,  // 338 check the panel; block the location permission
    600,  // 339 check it is kept in the profile; back to ask
    2000, // 340 check it is gone; delete the site's data
    600,  // 341 check it was deleted; close the panel; reload the page
    300,  // 342 check the page's data is gone
    900,  // 343 pin a tab: refused closes and moves, session; middle-click and Delete
    900,  // 344 check them and the strip's look; open a tab's context menu
    600,  // 345 check the menu; pin from it
    600,  // 346 check it pinned and gave focus back; Shift+F10 on the pinned tab
    600,  // 347 check it offers unpin only; Esc
    600,  // 348 check focus is back; unpin from the main menu
    300,  // 349 check it unpinned; unpin the last pinned tab, session
    1500, // 350 bookmark import: a known bookmark, the file, the list's button
    300,  // 351 check the import; export
    300,  // 352 check the export and its note
    300,  // 353 stray results and closed-list clicks do nothing
    1500, // 354 clear at quit: store data on the loopback page; open the settings
    600,  // 355 check the switch is off; turn it on
    600,  // 356 check it and the marker; leave the cache out
    300,  // 357 check the marker follows; the cache back in
    300,  // 358 check it; clear as a quit does; reload the page
    300,  // 359 check the page's data is gone; store it again
    300,  // 360 check it is stored; start as after a crash
    300,  // 361 check the start cleared it; reload the page
    300,  // 362 check the page's data is gone
    600,  // 363 appearance: check the default; pick Koyu
    600,  // 364 check dark everywhere; pick Light
    600,  // 365 check light; back to Same as Windows
    300,  // 366 check it follows Windows again; close the settings
    900,  // 367 Taser's update: a known newer version puts the dot on; open the menu
    600,  // 368 the menu offers it; pick it
    600,  // 369 the update page shows it; "Update" (the self-test's fails at once)
    600,  // 370 the failure is drawn, Taser stays; "Not now"
    300,  // 371 the page closed; the switch off takes the dot
    900,  // 372 ... and the menu item
    900,  // 373 with the switch off the page does not open; on again, a known version; open the page
    600,  // 374 "Update", then the switch off: the update is told to stop
    300,  // 375 it ends cancelled, Taser stays
    900,  // 376 the menu's update row, picked after the offer went, hides the overlay
    900, // 377 tab search: back to one tab; open eight pages (two on one address, one with user:pw@), the last stays active
    600, // 378 check the pages are open (gate: loaded and titled); mark each document
    600, // 379 type part of the second page's address from the last one
    600, // 380 check its row (gate: drawn): marked, its address, no history row beside it; Down
    600, // 381 check the address box and the live region (gate: Down heard); Enter
    600, // 382 check the switch (gate: the tab is active): no tab opened, old tab untouched, no reload, list closed
    900, // 383 type a word of a title (the tab switch's focus moves settle first)
    600, // 384 check title match, at most three tab rows, tab rows first, eight rows (gate: tab rows drawn); type another tab's address
    600, // 385 click its row (gate: drawn)
    600, // 386 check the switch and no reload (gate: the tab is active)
    900, // 387 type the address of the tab now current (focus moves settle first)
    600, // 388 check it is not offered (gate: its history row drawn); type the address of a page two tabs are on
    600, // 389 check it is offered once (gate: drawn); Down and Enter at once
    600, // 390 check the first of the two tabs is active (gate: switched); close another tab
    900, // 391 type that closed tab's address
    600, // 392 check it is not offered (gate: its history row drawn); type a tab's address
    600, // 393 check it is offered (gate: drawn); close that tab with the list up
    600, // 394 Down and Enter on the row of the closed tab
    600, // 395 check the address loaded in the current tab (gate: it has); type the address of the tab with user:pw@
    600, // 396 check the row shows no user:pw@ (gate: drawn); type the user name and password
    600, // 397 check no tab row (gate: none drawn); type three characters of a title
    600, // 398 check the title matches (gate: tab rows drawn); type two characters of it
    600, // 399 check no tab row for two (gate: none drawn); leave two tabs
    300, // 400 language: close the list and the extra tabs, check the start (gate: the scripts of step 399 are answered)
    900, // 401 open the settings, once the focus that closing the tabs gives back has moved
    600, // 402 check the page is English as Windows is (gate: drawn)
    300, // 403 pick Türkçe (gate: that check is answered)
    600, // 404 check Turkish is saved and the strip and the settings page are loaded again in it (gate: loaded)
    300, // 405 open the menu (gate: the checks are answered)
    600, // 406 check the menu (gate: drawn)
    300, // 407 the error page (gate: the check is answered)
    600, // 408 check the error page and the tab's title (gate: shown)
    300, // 409 a new tab (gate: the checks are answered)
    600, // 410 check the new tab page (gate: drawn); open the settings
    300, // 411 check the page opens on Türkçe (gate: drawn)
    300, // 412 pick English (gate: that check is answered)
    600, // 413 check English is back everywhere, the open new tab page too (gate: loaded); Windows is Turkish
    300, // 414 pick Same as Windows (gate: the checks are answered)
    600, // 415 check it is Turkish (gate: loaded); pick English with Windows still Turkish
    600, // 416 check the choice beats Windows (gate: loaded); Windows is English again
    300, // 417 downloads: start a slow download in one tab (gate: the scripts of step 416 are answered)
    300, // 418 check it runs, in flight, the strip busy (gate: started, bytes in, strip busy); pause it
    600, // 419 check the pause is no running and no failure, the strip not busy (gate: not running, strip idle); resume it
    600, // 420 check it runs again with more bytes, the strip busy (gate: running, more bytes, strip busy); cancel it
    600, // 421 check the cancel counts as stopped, the strip not busy (gate: ended, strip idle); a second tab
    300, // 422 windows: one window, one tab on a page; Ctrl+N (gate: the scripts of step 421 are answered)
    300, // 423 check the second window and its tab (gate: two windows, the second's strip ready); its strip posts two commands
    600, // 424 check the commands acted on the second window only and refused the other's tab (gate: its second tab); F11 in the second window
    300, // 425 check fullscreen and Esc are the second window's (gate: it is fullscreen); Esc from its tab's key hook
    300, // 426 check it left fullscreen (gate: it has); downloads and the update dot, read in both strips
    600, // 427 settings in the second window: appearance, then Türkçe (gate: the scripts of step 426 are answered)
    600, // 428 check both strips are Turkish (gate: both loaded again, the settings page back in the second)
    300, // 429 pick English (gate: the checks are answered)
    600, // 430 check both strips are English (gate: loaded again)
    300, // 431 the second window goes to a page (gate: the checks are answered)
    300, // 432 save the session and read it back; ask for the saved other window
    600, // 433 check it came back, then close it and the second window (gate: three windows, the new one ready)
    300, // 434 windows: two more windows asked for
    600, // 435 close the second window while the first is the one worked on (gate: three windows, all ready); the third opens its menu
    600, // 436 close the third window with its menu open (gate: its menu is up); the first still works
    300, // 437 a second window to keep for Exit
    300, // 438 the second window goes to a page (gate: two windows, the new one ready)
    600, // 439 Exit through the menu command: it asks to quit; the exit save holds both windows (gate: the page is the tab's)
    300, // 440 move a tab to a new window: a mark in its page, pin it, open its tab menu in the first window
    300, // 441 check the menu offers the move and a mute (gate: the menu is up); a forged tab number, then the tab itself
    600, // 442 check the tab moved with its page, its pin and its events (gate: two windows, the new one ready); its tab menu there
    300, // 443 check no move item for a window's only tab (gate: the scripts of step 442 are answered); mute through the menu
    300, // 444 check the mute and that the menu closed (gate: the tab is muted); open its tab menu again
    300, // 445 check the menu now says "Unmute tab" and the new strip lists the tab (gate: its tab menu is up); F11 in the new window
    300, // 446 check Esc is the moved tab's (gate: the new window is fullscreen); the new window closes
    300, // 447 open the main menu as the strip's button does
    300, // 448 Esc closes it; the keyboard is on the button (gate: the menu is up)
    300, // 449 downloads list: a slow download in one tab, into a folder of its own (gate: the scripts of step 448 are answered)
    300, // 450 check its row; Ctrl+J opens the page (gate: some of it is in)
    300, // 451 check the running row, the dialog and the names of its buttons (gate: the page is up); pause it
    600, // 452 check the pause on the row and the page, the keyboard stays in the row (gate: paused); resume it
    600, // 453 check it runs again (gate: running, more bytes); cancel it
    600, // 454 check the row and the page after the cancel (gate: failed as cancelled); Try again
    600, // 455 check the retry took a tab and a row of its own (gate: two rows, the new one running); close that tab
    600, // 456 check the parked webview and that the download went on (gate: parked, more bytes); cancel it
    600, // 457 check the parked webview is gone (gate: cancelled, none parked); Clear list
    300, // 458 check the list is empty; a stuck file and a held program are told to the model (gate: the scripts are answered)
    300, // 459 check both rows on the page (gate: the page is up); the flyout button
    600, // 460 check the page gave way to the flyout (gate: page closed, flyout open); a failed download, Ctrl+J
    600, // 461 Ctrl+J opens the page (gate: the flyout is shut)
    300, // 462 check the failed row on the page (gate: the page is up); Try again
    900, // 463 check the tab fetched the file and closed again (gate: done, tab count back)
    300, // 464 check the done row, its status line and the down arrow (gate: the page is up); Open and Show in folder
    300, // 465 check what the shell was asked (gate: both asked); the file goes; Open again
    300, // 466 check the page says it could not open (gate: said); Delete on the row
    600, // 467 check the row is gone (gate: it is); a program-named download
    900, // 468 check its row and the flyout, close it; a window (gate: the row and the flyout are there)
    600, // 469 the second window opens the page (gate: two windows, the new one ready)
    300, // 470 check it lists the same rows; remove one there (gate: its page is up)
    300, // 471 check the profile list lost it (gate: it is gone); the second window closes; a second tab
    300, // 472 five slow downloads, each in a tab of its own (gate: the scripts are answered)
    600, // 473 check all five run; close the five tabs (gate: five running, bytes in)
    900, // 474 check four webviews are parked and the oldest download is not followed; cancel the four (gate: four parked)
    900, // 475 check the parked webviews went with their downloads; a second tab (gate: none parked, four cancelled)
    600, // 476 start the page server; Ctrl+Shift+N asks for a private window
    900, // 477 check the window, its profile, caption and strip mark (gate: two windows, the new one ready)
    600, // 478 check the new tab page says what is kept; open the cookie page (gate: the note is drawn)
    600, // 479 read the cookie back (gate: the cookie page is loaded)
    900, // 480 check the cookie, the history and the session files; a second private tab (gate: the reading page is loaded)
    900, // 481 close the second private tab (gate: two tabs, its page loaded)
    300, // 482 check the closed tab is not remembered; open a page from the private tab (gate: one tab left)
    900, // 483 check the opened tab is private and no tab moves; its tab menu (gate: two tabs, its page loaded)
    300, // 484 check the tab menu has no move item (gate: the menu is up)
    600, // 485 forged commands, the popup, the profile's extensions, a handover; the main menu (gate: the answer is in)
    300, // 486 check the menu, the handover and that no window came; the cookie page in the first window (gate: the menu is up)
    600, // 487 check the cookie is not sent there and the history; a private download (gate: its page is loaded)
    600, // 488 check the two lists; the private downloads page (gate: the download is done)
    600, // 489 check the page; the normal downloads page (gate: the private page is up)
    900, // 490 check the other page; close the private window; ask for a new one (gate: both pages are up)
    900, // 491 open the cookie page in it (gate: two windows, the new one ready)
    600, // 492 check the cookie is gone; the history page (gate: the page is loaded)
    900, // 493 check the history page has no clear button; the settings page (gate: the history list is drawn)
    600, // 494 check the settings page has no clear row (gate: the settings page is up)
    900, // 495 close the private window; two tabs (gate: the answers are in)
    300, // 496 one tab; the two icon pages' servers; clear history and icons; the page with an icon (gate: one window, the tab loaded)
    300, // 497 check its icon is kept for its site; the page of another site without one (gate: loaded, the icon kept)
    900, // 498 check it got no icon, the first page's included; a new tab (gate: loaded; the check is for something that stayed away)
    300, // 499 check the new tab page's tiles (gate: drawn, the icon decoded)
    300, // 500 clear history; check the icons and the file copies went (gate: the answers are in)
    300, // 501 one tab; the two popup servers; the opener page (gate: one window, the tab loaded)
    300, // 502 check a window opened without a click is refused; click: window.open with features (gate: the page loaded)
    300, // 503 check the popup is a linked tab that posted back; the opener posts to it (gate: popup there, message in)
    300, // 504 check the popup closed itself and the opener's tab is back; open again (gate: tab gone, the opener sees it closed)
    300, // 505 check the second popup is linked; the opener closes it (gate: popup there, message in)
    300, // 506 check the opener closed it; open with noopener (gate: tab gone, the opener sees it closed)
    300, // 507 check it has no opener; click in the frame of another origin (gate: the noopener page's title)
    300, // 508 check the frame's window is linked; open with a tracking parameter (gate: popup there, message in)
    300, // 509 check the address was cleaned before any request; a request whose opener is gone (gate: the cleaned page loaded)
    300, // 510 check the page got null and no tab appeared; a request that cannot be held (gate: the page's answer)
    300, // 511 check the unlinked tab; a private window (gate: its page loaded)
    300, // 512 the opener page in the private window (gate: two windows, the private one ready)
    300, // 513 click in the private window (gate: the page loaded)
    300, // 514 check the private popup (gate: popup there, message in)
    300, // 515 close the private window; two tabs for the finale (gate: the answers are in)
    300, // 516 check the top rows are the resize handle in a restored window and the close button's size; two tabs; maximize (gate: restored, the strip drawn)
    300, // 517 check the top and bottom rows of the tab bar belong to the tab and its close button, and what the button's hit area leaves out; restore (gate: maximized, two tabs drawn)
    300, // 518 one tab; seed a site with an icon and one without; open example.org (gate: one window, the tab loaded)
    300, // 519 type "glyph" as keys do (gate: example.org loaded, no list)
    600, // 520 check the completion, the glyph row and the search row; type "example.n" (gate: the list for "glyph" is drawn)
    600, // 521 check the completion and the site's icon; Enter (gate: the list for "example.n" is drawn)
    600, // 522 check Enter opened example.net; type after a deletion (gate: example.net loaded, no list)
    600, // 523 check no completion after a deletion; type "example.n" (gate: the list is drawn)
    300, // 524 Esc (gate: the input is completed)
    300, // 525 check the completion went and the list stayed; Esc (gate: the input is "example.n", list up)
    300, // 526 check the list closed; type text with a space (gate: the list is closed)
    600, // 527 check no completion for it, the search row alone; down (gate: the search row alone is drawn)
    300, // 528 check the search row chosen and announced; Enter (gate: the announcement)
    900, // 529 check the search opened; type in an IME composition (gate: the search page loaded)
    600, // 530 check no completion in a composition; type text nothing starts with (gate: the list is drawn)
    300, // 531 check a late completion is not applied; down onto the search row (gate: the search row alone is drawn)
    300, // 532 put other text in the box, as a late edit would; Enter (gate: the search row is announced)
    600, // 533 check Enter opened the box's text, not the chosen row; seed an http-only site; type its first letters (gate: example.org loaded)
    300, // 534 check the completion; Enter (gate: the list is drawn)
    300, // 535 check Enter opened the site's own address; two tabs for the finale (gate: the site loaded)
    300, // 536 own start: one tab, no overlay; open the menu (gate: one tab loaded, window restored)
    300, // 537 click Settings in the menu (gate: the menu is up)
    500, // 538 check the tab, its address and title, the page's landmarks; ask the address bar for the page at a section from the other tab (gate: the page drawn)
    500, // 539 check the address switched to the one tab at its section, the gear and the mark, the search; click a section and change the search engine (gate: at privacy)
    300, // 540 check the section moved and the change took effect; put the engine back; the page tries to leave (gate: at about, engine Bing)
    600, // 541 check the page stayed; a content page asks for the settings page (gate: engine back, scripts answered)
    600, // 542 check no window or tab opened and the content page was refused; Ctrl+W (gate: the refusal had time)
    300, // 543 check the tab closed and is remembered; Ctrl+Shift+T (gate: closed, one tab)
    300, // 544 check the tab is back, the session keeps its address; type a web address in it (gate: the page drawn)
    300, // 545 check it became that page (gate: loaded, two tabs)
    300, // 546 open the settings tab again
    300, // 547 close every web tab, so no web page is open; clear browsing data from the settings tab (gate: the page drawn)
    500, // 548 check the data was cleared through a hidden page, and answered; make two tabs again (gate: the answer came)
    300, // 549 own start: one tab; load the page that will sleep (gate: one tab loaded)
    300, // 550 open a second tab (gate: the first page loaded)
    300, // 551 its page asks for the location (gate: the second page loaded)
    300, // 552 open the settings tab (gate: the request was seen)
    300, // 553 choose 5 minutes and recent switching in the page (gate: the page drawn)
    500, // 554 check both reached the app; open a tab that stays loading, then the tab in use (gate: the settings)
    300, // 555 shorten the time a tab has to be unused (gate: the tab in use loaded)
    600, // 556 check the unused tab is suspended and the others are not; navigate it (gate: it is suspended)
    300, // 557 check the sleeping tab loaded the address; mark its page, let it sleep again (gate: loaded)
    300, // 558 activate it (gate: suspended)
    300, // 559 check it woke with its state and runs script; leave it (gate: awake)
    300, // 560 clear browsing data with only the sleeping tab to go through (gate: suspended again)
    500, // 561 check it was answered; turn sleeping off in the settings (gate: the answer came)
    300, // 562 check it woke; three tabs; Ctrl+Tab with Ctrl held, then released (gate: awake)
    300, // 563 check the release ended the walk; one more Ctrl+Tab (gate: no walk)
    300, // 564 check the order; Ctrl+PageDown keeps the strip's; setting off, so does Ctrl+Tab (gate: no walk)
    300, // 565 open the settings; the two web tabs are left unused (gate: no walk, settings closed)
    300, // 566 check a privacy switch: HTTPS-only wakes nothing, GPC wakes both (gate: both suspended)
    300, // 567 check they sleep again; allow one site to notify (gate: both suspended again)
    300, // 568 let them go unused once more (gate: the permission is saved)
    300, // 569 check the site that may notify stayed awake; take that back (gate: it was kept, the other sleeps)
    300, // 570 check it sleeps now; open a second tab of its site (gate: suspended)
    300, // 571 open that site's information panel (gate: the tab loaded, the first one asleep)
    300, // 572 allow notifications in the panel (gate: the panel is drawn)
    300, // 573 check the site's sleeping tab woke and no other; clean up (gate: the panel says saved)
    300, // 574 own start: one tab; load a page (gate: one window, restored)
    300, // 575 open the settings tab (gate: the page loaded)
    500, // 576 check the new settings' defaults; change all three on the page (gate: the page drawn)
    300, // 577 check they reached Rust; change them back (gate: they took effect)
    300, // 578 make 150 % the default; check the open tab; a new tab (gate: they are back)
    300, // 579 check the new tab starts at it; go to another site (gate: loaded)
    300, // 580 check it holds there and the strip shows no zoom; zoom in (gate: loaded)
    300, // 581 check the strip shows the zoom; reset it (gate: the tab zoomed, the strip drawn)
    300, // 582 check reset went to the default, the settings page to 100 %; zoom the first tab out (gate: reset)
    500, // 583 put the default back to 100 %; check only the followers moved (gate: zoomed out)
    300, // 584 open the settings, so that a tab at the default is behind (gate: its page has answered)
    300, // 585 make 150 % the default while that tab sleeps (gate: it is suspended)
    500, // 586 check it took the zoom; go to it
    300, // 587 check its page shows the zoom (gate: it is awake)
    300, // 588 one tab again; Ctrl+N
    300, // 589 a second tab in the new window; click its close button (gate: two windows ready)
    500, // 590 check the question; Esc (gate: it is drawn)
    300, // 591 check the window stayed; close button again (gate: the question is gone)
    500, // 592 tick don't ask again, cancel (gate: the question is drawn)
    300, // 593 check nothing changed; close button again (gate: the question is gone)
    500, // 594 tick don't ask again, close (gate: the question is drawn)
    300, // 595 check the window closed and the question is off; Ctrl+N (gate: one window)
    300, // 596 a second tab in the new window; click its close button (gate: two windows ready)
    300, // 597 check it closed unasked; turn the question on; Ctrl+N (gate: one window)
    300, // 598 click the one-tab window's close button (gate: two windows ready)
    500, // 599 check it closed unasked; start blank, a second tab, Ctrl+Shift+Q (gate: one window)
    500, // 600 check quitting asks; cancel (gate: the question is drawn)
    300, // 601 check nothing quit; ask where to save; a download (gate: the question is gone)
    500, // 602 check it waits for its path; cancel the dialog (gate: a dialog is due)
    900, // 603 check nothing was saved; download again
    300, // 604 a second download from another tab (gate: a dialog is due)
    300, // 605 check one dialog at a time; close the first tab; pick a path (gate: one waits)
    500, // 606 check the file and the next dialog; cancel it (gate: saved, the next dialog due)
    300, // 607 check the closed tab's view is gone; two tabs for the finale (gate: let go)
    300, // 608 own start: one tab, a screenshot folder; open a page with two videos (gate: one tab loaded, window restored)
    300, // 609 Ctrl+Shift+Y (gate: the videos have frames)
    500, // 610 check the playing one is out; open the menu (gate: a video is in picture in picture)
    300, // 611 click Picture in picture (gate: the menu is up)
    500, // 612 check it came back; a video that asks not to be taken (gate: none is out)
    300, // 613 Ctrl+Shift+Y (gate: the video has frames)
    500, // 614 check the message and its line; a video in a sandboxed frame (gate: the message)
    300, // 615 Ctrl+Shift+Y (gate: loaded)
    300, // 616 check the message; a page with no video (gate: the message)
    300, // 617 Ctrl+Shift+Y (gate: loaded)
    300, // 618 check the message; open the menu (gate: the message)
    300, // 619 click Screenshot (gate: the menu is up)
    500, // 620 check the file and the message; Ctrl+Shift+S (gate: the message names the file)
    500, // 621 check the second file; open the settings (gate: two whole files)
    300, // 622 Ctrl+Shift+S (gate: the settings are shown)
    300, // 623 check it was refused; close the tab (gate: the message)
    500, // 624 check the line went; the video page again (gate: no message)
    300, // 625 Ctrl+Shift+Y (gate: the videos have frames)
    300, // 626 a new tab over it; unused tabs sleep at once (gate: the video is out)
    300, // 627 check the tab was kept awake; take the video back (gate: it was passed over)
    300, // 628 check it sleeps now; the setting back; a page with no video (gate: it is suspended)
    300, // 629 F11 and at once Ctrl+Shift+Y (gate: loaded)
    300, // 630 check the notice stayed; F11 (gate: the message waits)
    300, // 631 check the message followed (gate: the message)
    300, // 632 reader view: one tab, the page with an article (gate: one window, scripts answered)
    300, // 633 check no reader view; Ctrl+Shift+U (gate: the page loaded)
    600, // 634 check the reader and what it drew; it posts other channels' commands; zoom in (gate: drawn)
    600, // 635 check nothing else heard them, and the zoom; Ctrl+click its link (gate: scripts answered)
    300, // 636 check the background tab; close it; Back (gate: two tabs)
    300, // 637 check the page is back; open the menu (gate: one tab, no reader)
    500, // 638 check the menu's row; click it (gate: the menu is up)
    300, // 639 check the reader; open the menu (gate: drawn)
    500, // 640 check the row leaves the reader; its Back button (gate: the menu is up)
    300, // 641 check the page is back; Ctrl+Shift+U (gate: no reader)
    300, // 642 follow the reader's link; its address waits for its page (gate: drawn)
    300, // 643 check the page went there; Ctrl+Shift+U on a page without an article (gate: loaded)
    300, // 644 check it says so (gate: drawn)
    300, // 645 load the page with the article again (gate: scripts answered)
    300, // 646 Ctrl+Shift+U (gate: loaded)
    300, // 647 the page changes its address (gate: drawn)
    300, // 648 check the reader closed; Ctrl+Shift+U (gate: no reader, the new address)
    300, // 649 open another tab (gate: drawn)
    500, // 650 check the reader is hidden; back to its tab (gate: two tabs)
    500, // 651 check it is shown; close its tab (gate: the reader view shows)
    500, // 652 check it is gone; open the menu on the new tab page (gate: one tab)
    500, // 653 check the row is greyed; a second tab (gate: the menu is up)
    300, // 654 own start: one tab, no test key; open the settings at Startup (gate: one tab loaded, window restored)
    300, // 655 check the switch is off; turn it on (gate: the section drawn)
    300, // 656 check the test's value was written; turn it off as Task Manager does (gate: the value is there)
    300, // 657 check the page says Windows turned it off; switch off (gate: the note is shown)
    300, // 658 check the value is gone; write one for another program (gate: the value is gone)
    300, // 659 check the page names the other program; load example.com (gate: the note is shown)
    300, // 660 store a cookie and storage; save a permission for two sites (gate: example.com loaded)
    300, // 661 open the settings at Site permissions (gate: both permissions saved)
    500, // 662 check the rows and their names; ask for sites not listed; reset one site (gate: both rows drawn)
    500, // 663 check only that site's row went; ask to delete the other's data (gate: one row gone)
    300, // 664 check it asks first; Esc (gate: the question is shown)
    300, // 665 check nothing was deleted; ask again and confirm (gate: the question is closed)
    600, // 666 check the data is gone; reset the site (gate: the page says it was deleted)
    300, // 667 store a cookie again (gate: the row is gone)
    300, // 668 ask to delete the data of the site, no longer listed (gate: the script answered)
    900, // 669 check the cookie stayed; two tabs for the next suite (fixed: nothing should happen)
    300, // 670 own start: one tab with a page and three more beside it (gate: restored)
    300, // 671 open a tab's menu (gate: the page loaded, four tabs in the strip)
    300, // 672 check its group items; "Add to new group" (gate: the menu is drawn)
    300, // 673 check the chip and the marked tab; open the next tab's menu (gate: the chip is drawn)
    300, // 674 check "Add to group"; click it (gate: the menu offers one group)
    300, // 675 check it joined; Shift+F10 on the chip (gate: the chip counts two)
    300, // 676 check the group menu; type a name, arrow to a colour (gate: the name has the keyboard)
    300, // 677 check both arrived; Enter (gate: the group has them)
    300, // 678 check the chip; activate a grouped tab, collapse (gate: the chip has the keyboard)
    300, // 679 check the hidden tabs; Ctrl+PgDn over them (gate: the next shown tab loaded)
    300, // 680 check they were skipped; Ctrl+2 to a hidden one (gate: it got there)
    300, // 681 check the group opened; window.open from its page (gate: that page loaded)
    300, // 682 check the new tab joined; Ctrl+T (gate: its page loaded)
    300, // 683 check it did not; close it and the child, reopen (gate: the new tab is there)
    300, // 684 check the child is back in the group; close it (gate: its page loaded)
    300, // 685 drag a tab into the group (gate: the strip has four tabs)
    300, // 686 check it joined; drag it out (gate: it is a member)
    300, // 687 check it left; collapse from outside (gate: it is no member)
    300, // 688 check session.json; restore it (gate: collapsed)
    300, // 689 check the restored strip; pin a tab, open its menu (gate: the restored page loaded)
    300, // 690 check it has no group items; Esc (gate: the menu is drawn)
    300, // 691 right click the chip (gate: the menu is closed)
    300, // 692 check the group menu; "Close group" (gate: the name has the keyboard)
    300, // 693 check the question; Esc (gate: the question is drawn)
    300, // 694 check the group is kept; right click the chip (gate: the question is closed)
    300, // 695 "Close group" again (gate: the name has the keyboard)
    300, // 696 confirm (gate: the question is drawn)
    300, // 697 check the tabs are gone; group all that is left and collapse it (gate: the group is gone)
    300, // 698 check a new tab opened; right click the chip (gate: the chip is collapsed)
    300, // 699 "Ungroup" (gate: the name has the keyboard)
    300, // 700 check the tabs stayed; two tabs for the finale (gate: the chip is gone)
    300, // 701 four tabs on pages of their own (gate: no load under way)
    300, // 702 group two, close two; Ctrl+H (gate: the four loaded and titled)
    300, // 703 check the block, its rows and the keys; search (gate: two rows drawn)
    300, // 704 check the search hides the block; empty it (gate: the block is hidden)
    300, // 705 another tab is closed meanwhile; click the older row (gate: two rows drawn)
    300, // 706 check that tab is back; Ctrl+H again (gate: loaded, the panel closed, the page focused)
    300, // 707 check one row; close another tab, redraw (gate: one row drawn)
    300, // 708 the next open is refused; click the older row (gate: two rows drawn)
    300, // 709 check the entry kept its place; reopen the newer elsewhere, click its row (gate: refused)
    300, // 710 check nothing opened; close another tab, redraw (gate: one row drawn)
    300, // 711 the older row's x: it arms, then forgets (gate: two rows drawn)
    300, // 712 check only that entry went; Ctrl+Shift+N (gate: one row drawn)
    300, // 713 Ctrl+H in the private window (gate: its strip and tab are there)
    300, // 714 check it has no block, reopens and forgets nothing (gate: its list is drawn)
    300, // 715 close the private window (gate: its script answered)
    300, // 716 the settings in a tab between the others (gate: one window)
    300, // 717 close it; Ctrl+H (gate: there is a settings tab)
    300, // 718 click its row (gate: two rows drawn)
    300, // 719 check it is back where it was; close it, Ctrl+H (gate: the panel closed)
    300, // 720 "Delete all history" (gate: one row drawn)
    300, // 721 check the block is gone; two tabs for the finale (gate: no history, no rows)
    300, // 722 close one tab; last tab close quits (gate: restored, two tabs)
];

/// What a new tab page shows: `main` (it is there), `ph` (the search box's
/// placeholder), `bad` (tiles that are not web addresses), `ex` (a tile for
/// example.com or example.org).
const NEWTAB_JS: &str = "(() => { const q = document.getElementById('xb-q'); \
    const hrefs = [...document.querySelectorAll('#xb-newtab a.tile')].map((a) => a.href); \
    return 'main=' + !!document.getElementById('xb-newtab') + ';ph=' + (q ? q.placeholder : '') \
    + ';bad=' + hrefs.filter((h) => !/^https?:/.test(h)).length \
    + ';ex=' + hrefs.some((h) => /^https:\\/\\/example\\.(com|org)\\//.test(h)); })()";

/// How the new tab page is laid out, as `key=value` fields: `word` (the
/// wordmark), `pill` (the search box is 46 px tall with fully rounded ends),
/// `glass` (the magnifier is an `svg` in the form that a screen reader skips),
/// `centred` (the box's middle is the page's middle, within 2 px), `round` (the
/// first tile's disc is a circle), `cell` (a tile is 112 px wide), `sr` (the
/// sites' heading is there but 1 px, the list is named by it) and `label`
/// (labels are on one line, cut with an ellipsis).
const NEWTAB_LOOK_JS: &str = "(() => { const q = document.getElementById('xb-q'); \
    const cs = (e, p) => (e ? getComputedStyle(e)[p] : ''); \
    const box = q ? q.getBoundingClientRect() : { left: 0, right: 0, height: 0 }; \
    const mid = document.documentElement.clientWidth / 2; \
    const h2 = document.querySelector('#xb-sites h2'), ul = document.querySelector('#xb-sites ul'); \
    const tile = document.querySelector('#xb-sites a.tile'), li = document.querySelector('#xb-sites li'); \
    const label = document.querySelector('#xb-sites .label'); \
    const glass = document.querySelector('#xb-search > svg'); \
    return 'word=' + (document.querySelector('#xb-newtab > h1') || {}).textContent \
    + ';pill=' + (box.height === 46 && parseFloat(cs(q, 'borderTopLeftRadius')) >= 23) \
    + ';glass=' + (!!glass && glass.getAttribute('aria-hidden') === 'true') \
    + ';centred=' + (Math.abs((box.left + box.right) / 2 - mid) <= 2) \
    + ';round=' + (cs(tile && tile.querySelector('.icon'), 'borderTopLeftRadius') === '50%') \
    + ';cell=' + (!!li && li.getBoundingClientRect().width === 112) \
    + ';sr=' + (!!h2 && h2.getBoundingClientRect().width <= 1 && !!ul && ul.getAttribute('aria-labelledby') === h2.id) \
    + ';label=' + (cs(label, 'whiteSpace') === 'nowrap' && cs(label, 'textOverflow') === 'ellipsis'); })()";

/// The settings page's status line and home box.
/// The settings page's clear-at-quit controls: `on` (the switch), `kinds`
/// (their group shown) and `h`/`k`/`c` (history, cookies, cache ticked).
const EXIT_CLEAR_JS: &str = "(() => { const g = (id) => document.getElementById(id); \
    return `on=${g('s-exit').checked};kinds=${!g('s-exit-kinds').hidden};h=${g('s-exit-history').checked};\
    k=${g('s-exit-cookies').checked};c=${g('s-exit-cache').checked}`; })()";

/// Site data for the clear-at-quit steps to remove.
const EXIT_DATA_SET_JS: &str =
    "localStorage.setItem('xbexit', '1'); document.cookie = 'xbexit=1; max-age=3600; path=/';";
const EXIT_DATA_JS: &str = "`ls=${localStorage.getItem('xbexit')};ck=${document.cookie.includes('xbexit=1')}`";

/// What `exit-clear.json` says is owed after a crash, as `h,k,c` (history,
/// cookies, cache), once the writes are on disk.
fn exit_marker(app: &App) -> String {
    crate::store::flush(Duration::from_secs(2));
    let Some(path) = app.settings.exit_marker.path() else { return "no marker".into() };
    let Ok(text) = std::fs::read_to_string(path) else { return "unreadable".into() };
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let b = |k: &str| if v[k] == true { "1" } else { "0" };
    format!("{},{},{}", b("history"), b("cookies"), b("cache"))
}

const HOME_STATUS_JS: &str =
    "'s=' + document.getElementById('s-status').textContent + ';v=' + document.getElementById('s-home').value";

/// The run cannot start, so it stops before it begins: `selftest.log` says
/// why (the workflow shows it), as the first and only line.
fn startup_failed(name: &str, why: &str) {
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::remove_file(dir().join("selftest.log"));
    log(&format!("FAIL {name} -- {why}"));
}

/// The test hosts could not be started.
pub fn test_hosts_failed(why: &str) {
    startup_failed("test-hosts-start", why);
}

/// `XB_SELFTEST_SUITES` (see `choose_suites`) is not a list of suites.
pub fn suites_failed(why: &str) {
    startup_failed("selftest-suites", why);
}

pub fn start(proxy: Proxy) {
    if reached_in_child("selftest") {
        return;
    }
    if shots::wanted() {
        return shots::start(proxy);
    }
    // Zero of the log's `+s` prefix: the whole run, step 0's wait included.
    LOG_START.get_or_init(std::time::Instant::now);
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::remove_file(dir().join("selftest.log"));
    let plan = plan();
    if let Some(chosen) = &plan.chosen {
        log(&format!("INFO suites chosen: {} (expecting {} checks)", chosen.join(","), plan.expected));
    }
    std::thread::spawn(move || {
        for (n, wait) in &plan.items {
            std::thread::sleep(Duration::from_millis(*wait));
            if !drive(&proxy, *n) {
                return;
            }
        }
    });
}

/// What the UI thread tells the clock thread about the step it was asked to
/// run (`ANSWER`).
const ASKED: u8 = 0;
/// The step ran.
const RAN: u8 = 1;
/// The step's gate is not open yet.
const NOT_READY: u8 = 2;
/// A script the gate waited on said it is open.
const READY: u8 = 3;

static ANSWER: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(ASKED);
/// Counts the asks, so a script's late answer to an old one is ignored.
static ASK: AtomicU32 = AtomicU32::new(0);
/// The step (plus one) whose gate is open: its condition held, or it was
/// waited for too long.
static OPEN: AtomicU32 = AtomicU32::new(0);

/// How long the clock thread waits for a step's gate, and between two looks.
const GATE_MAX: Duration = Duration::from_secs(25);
const GATE_POLL: Duration = Duration::from_millis(150);
/// How long it waits for the UI thread to answer one ask (a script that
/// never answers is asked again).
const ANSWER_MAX: Duration = Duration::from_secs(30);

/// Sends step `n` to the UI thread, again and again while its gate (`gate`)
/// is closed, and returns once it has run. `false`: the app is gone.
fn drive(proxy: &Proxy, n: u32) -> bool {
    let began = std::time::Instant::now();
    let mut waited = false;
    loop {
        ASK.fetch_add(1, Ordering::SeqCst);
        ANSWER.store(ASKED, Ordering::SeqCst);
        if proxy.send_event(UserEvent::Test(n)).is_err() {
            return false;
        }
        let asked = std::time::Instant::now();
        let mut answer = ASKED;
        while answer == ASKED && asked.elapsed() < ANSWER_MAX {
            std::thread::sleep(Duration::from_millis(5));
            answer = ANSWER.load(Ordering::SeqCst);
        }
        match answer {
            RAN => {
                // Not for the finale: its run has written DONE, which stays the
                // log's last line (CI reads it there).
                if waited && n != FINAL_STEP {
                    log(&format!(
                        "INFO step {n} ran {} ms after it was first asked for (its gate)",
                        began.elapsed().as_millis()
                    ));
                }
                return true;
            }
            READY => OPEN.store(n + 1, Ordering::SeqCst),
            _ if began.elapsed() >= GATE_MAX => {
                log(&format!(
                    "INFO step {n}: its gate did not open in {} ms, running it anyway{}",
                    GATE_MAX.as_millis(),
                    unanswered_note()
                ));
                OPEN.store(n + 1, Ordering::SeqCst);
            }
            _ => std::thread::sleep(GATE_POLL),
        }
        waited = true;
    }
}

fn capture(app: &App, name: &str) {
    let path = dir().join(format!("{name}.png"));
    let _ = crate::native::capture_png(&app.win().ui, &dir().join(format!("{name}-ui.png")));
    if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
        let _ = crate::native::capture_png(v, &path);
    }
}

fn visible(v: &wry::WebView) -> bool {
    let mut b = windows::core::BOOL(0);
    unsafe {
        let _ = v.controller().IsVisible(&mut b);
    }
    b.as_bool()
}

/// Takes tab `id`'s webview away (hidden first, as `close_tab` does), leaving
/// the tab as one whose webview could not be made.
fn drop_view(app: &mut App, id: TabId) {
    if let Some(i) = app.win().views.iter().position(|(v, _)| *v == id) {
        let (_, view) = app.win_mut().views.remove(i);
        let _ = view.set_visible(false);
        drop(view);
    }
}

fn active_url(app: &App) -> String {
    app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).map(|t| t.url.clone()).unwrap_or_default()
}

fn active_title(app: &App) -> String {
    app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).map(|t| t.title.clone()).unwrap_or_default()
}

fn ui_js(app: &App, js: &str) {
    let _ = app.win().ui.evaluate_script(js);
}

fn page_js(app: &App, js: &str) {
    if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
        let _ = v.evaluate_script(js);
    }
}

/// Exactly one content view visible, and it is the active tab's.
fn only_active_visible(app: &App) -> bool {
    let active = app.win().tabs.active();
    app.win().views.iter().all(|(id, v)| visible(v) == (Some(*id) == active))
}

/// Types `text` into the focused address bar as an edit (an `input` event),
/// which asks for suggestions. The edit is a paste, which the address bar
/// leaves without a completion (`xbSuggest`): the steps that use this are
/// about the list, not about what the input shows.
fn suggest_type(app: &App, text: &str) {
    let _ = app.win().ui.focus();
    type_in_focused_address(app, text);
}

/// `suggest_type` for an address bar that already has focus. No
/// `WebView::focus`: called right after a queued read, it blurred the address
/// (and the window) before that read ran, and the blur puts the page's URL
/// back in the field.
fn type_in_focused_address(app: &App, text: &str) {
    let mut lit = String::new();
    crate::tabs::push_json_str(&mut lit, text);
    ui_js(
        app,
        &format!(
            "(() => {{ const a = document.getElementById('address'); a.focus(); a.value = {lit}; \
             a.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: 'insertFromPaste' }})); }})()"
        ),
    );
}

/// A key-down on the address input (as the page sees a real key).
fn address_key(app: &App, key: &str) {
    ui_js(
        app,
        &format!(
            "document.getElementById('address').dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', bubbles: true, cancelable: true }}))"
        ),
    );
}

/// What to run in the settings page once it has said it is ready and been
/// drawn (`settings_page_ready`): a step that opens the settings tab and
/// acts in it at once cannot wait for a page that is still loading.
static AFTER_READY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Opens the settings tab (at a section, if asked) and runs `js` in its page
/// as soon as the page is ready.
fn open_settings_then(app: &mut App, section: Option<crate::settings::Section>, js: &str) {
    // A tab that is open has its page loaded: no ready to wait for.
    let open = app.win().tabs.settings_tab().is_some();
    if !open {
        *AFTER_READY.lock().unwrap() = Some(js.to_string());
    }
    crate::settings::open(app, section);
    if open {
        settings_js(app, js);
    }
}

/// The settings page of tab `tab` said it is ready and has been drawn
/// (called by `settings::on_ready`).
pub fn settings_page_ready(app: &App, tab: TabId) {
    let Some(js) = AFTER_READY.lock().unwrap().take() else { return };
    if let Some(v) = app.view(tab) {
        let _ = v.evaluate_script(&js);
    }
}

/// A change the settings page would ask for, sent as it does (through the
/// window's settings tab, opened if need be and closed again: the shown tab
/// stays the one the step was in).
fn settings_cmd(app: &mut App, cmd: crate::settings::SettingsCmd) {
    crate::settings::open(app, None);
    if let Some(tab) = app.win().tabs.settings_tab() {
        app.handle(UserEvent::SettingsPage(tab, cmd));
    }
    close_settings(app);
}

fn settings_js(app: &App, js: &str) {
    if let Some(v) = settings_view(app) {
        let _ = v.evaluate_script(js);
    } else {
        check("settings-tab-exists", false, "no settings tab");
    }
}

fn overlay_js(app: &App, js: &str) {
    if let Some(v) = app.win().overlay.view() {
        let _ = v.evaluate_script(js);
    } else {
        check("overlay-exists", false, "no overlay webview");
    }
}

/// The overlay is hidden, as a mode and as a webview.
fn overlay_closed(app: &App) -> bool {
    app.win().overlay.mode == Mode::Hidden && !app.win().overlay.view().is_some_and(visible)
}

fn type_in_address(app: &App, text: &str) {
    let mut lit = String::new();
    crate::tabs::push_json_str(&mut lit, text);
    ui_js(
        app,
        &format!(
            "(() => {{ const a = document.getElementById('address'); a.focus(); a.value = {lit}; \
             a.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', bubbles: true }})); }})()"
        ),
    );
}

thread_local! {
    static SAVED: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Values carried from one step to a later one.
    static MEM: std::cell::RefCell<Vec<(&'static str, i64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn remember(key: &'static str, value: i64) {
    MEM.with(|m| {
        let mut m = m.borrow_mut();
        m.retain(|(k, _)| *k != key);
        m.push((key, value));
    });
}

fn recall(key: &'static str) -> i64 {
    MEM.with(|m| m.borrow().iter().find(|(k, _)| *k == key).map_or(-1, |(_, v)| *v))
}

/// URLs the gesture page tries to open; only the last is a web URL.
const GESTURE_URLS: [&str; 6] = [
    "file:///C:/Windows/win.ini",
    "about:blank",
    "data:text/html,hi",
    "xb://ui/index.html",
    "ftp://example.com/",
    "https://example.com/?from=window-open",
];

/// Vertical centre (page coordinates) of gesture-page button `row`.
fn row_y(row: usize) -> f64 {
    (row as f64 + 0.5) * (800.0 - crate::app::UI_HEIGHT) / 6.0
}

const NONE: Mods = Mods { ctrl: false, shift: false, alt: false };
const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false };
const ALT: Mods = Mods { ctrl: false, shift: false, alt: true };
const ALTGR: Mods = Mods { ctrl: true, shift: false, alt: true };
/// Virtual-key codes of Ctrl+D and Ctrl+Shift+O (bookmarks).
const BM_D: u32 = 0x44;
const BM_O: u32 = 0x4F;

/// The active tab's committed page address, as the star sees it.
fn page_url(app: &App) -> String {
    app.win()
        .tabs
        .active()
        .and_then(|id| app.win().tabs.get(id))
        .map(|t| crate::history::without_userinfo(&t.page_url))
        .unwrap_or_default()
}

/// bookmarks.json as parsed from disk.
fn bm_file(app: &App) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(app.bookmarks.path()?).ok()?).ok()
}

// ------------------------------------------- bookmark import and export

/// Already bookmarked before the import: the file's copy is skipped.
const BM_HAVE: &str = "https://xb-import-have.example/";
const BM_IMP_A: &str = "https://xb-import-a.example/";
/// As the file has it, `&amp;` decoded.
const BM_IMP_B: &str = "https://xb-import-b.example/p?q=1&r=2";
/// The title of B, decoded: markup in it must stay text in an export.
const BM_IMP_B_TITLE: &str = "Beta \"q\" 'a' </A><script>";

/// A Chrome-style export: nested folders, a link already bookmarked, a
/// repeat, three addresses that are not web pages.
const BM_IMPORT_FILE: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE=\"1700000000\" PERSONAL_TOOLBAR_FOLDER=\"true\">Yer imleri çubuğu</H3>
    <DL><p>
        <DT><A HREF=\"https://xb-import-a.example/\" ADD_DATE=\"1700000000\" ICON=\"data:image/png;base64,AAAA\">Alfa &amp; &lt;b&gt;</A>
        <DT><H3>İç</H3>
        <DL><p>
            <DT><A HREF=\"https://xb-import-b.example/p?q=1&amp;r=2\" ADD_DATE=\"1700000001\">Beta &quot;q&quot; &#39;a&#39; &lt;/A&gt;&lt;script&gt;</A>
        </DL><p>
    </DL><p>
    <DT><A HREF=\"https://xb-import-have.example/\">Kopya</A>
    <DT><A HREF=\"https://xb-import-a.example/\">Tekrar</A>
    <DT><A HREF=\"javascript:alert(1)\">JS</A>
    <DT><A HREF=\"data:text/html,x\">Data</A>
    <DT><A HREF=\"file:///C:/Windows/win.ini\">Dosya</A>
</DL><p>
";

fn bm_note_js() -> &'static str {
    "`list=${!document.getElementById('bm-list').hidden};note=${document.getElementById('bm-note').textContent}`"
}

/// Step 350: the list's "Import…" with the file preset (no dialog).
fn bm_import_start(app: &mut App) {
    crate::overlay::close(app);
    app.bookmarks.add(BM_HAVE, "Zaten var");
    let path = dir().join("bm-import.html");
    if let Err(e) = std::fs::write(&path, BM_IMPORT_FILE) {
        check("bm-import-file-written", false, e);
    }
    app.bookmarks.test_pick = Some(path);
    crate::bookmarks::open_list(app);
    overlay_eval(
        app,
        "bm-transfer-buttons",
        "(() => { const i = document.getElementById('bm-import'), e = document.getElementById('bm-export'); \
         return `imp=${i.textContent};exp=${e.textContent};tab=${i.tabIndex}/${e.tabIndex};shown=${!!i.offsetParent && !!e.offsetParent}`; })()",
        |r| {
            let ok = field(&r, "imp") == "Import…"
                && field(&r, "exp") == "Export…"
                && field(&r, "tab") == "0/0"
                && field(&r, "shown") == "true";
            check("bm-transfer-buttons", ok, &r);
        },
    );
    overlay_click(app, "#bm-import");
}

/// Step 351: what the import added and said; then "Export…".
fn bm_import_check(app: &mut App) {
    let b = &app.bookmarks;
    check(
        "bm-import-adds-web-links",
        b.contains(BM_IMP_A) && b.contains(BM_IMP_B) && !b.transferring() && b.test_pick.is_none(),
        format!("a={} b={} busy={}", b.contains(BM_IMP_A), b.contains(BM_IMP_B), b.transferring()),
    );
    let titles: Vec<(&str, &str)> = b.items().iter().map(|i| (i.url.as_str(), i.title.as_str())).collect();
    let unsafe_kept = titles.iter().any(|(u, _)| !u.starts_with("http"));
    let title = |u: &str| titles.iter().find(|(x, _)| *x == u).map(|(_, t)| *t);
    check(
        "bm-import-skips-unsafe-and-known",
        !unsafe_kept
            && title(BM_HAVE) == Some("Zaten var")
            && title(BM_IMP_A) == Some("Alfa & <b>")
            && title(BM_IMP_B) == Some(BM_IMP_B_TITLE),
        format!("{titles:?}"),
    );
    let flushed = crate::store::flush(Duration::from_secs(5));
    let on_disk: Vec<String> = bm_file(app)
        .and_then(|v| {
            v["items"].as_array().map(|a| a.iter().filter_map(|i| i["url"].as_str().map(String::from)).collect())
        })
        .unwrap_or_default();
    check(
        "bm-import-saved",
        flushed && [BM_HAVE, BM_IMP_A, BM_IMP_B].iter().all(|u| on_disk.iter().any(|d| d == u)),
        format!("flushed={flushed} {on_disk:?}"),
    );
    check(
        "bm-import-reopens-the-list",
        app.win().overlay.mode == Mode::Bookmarks,
        format!("mode {:?}", app.win().overlay.mode),
    );
    overlay_eval(app, "bm-import-note", bm_note_js(), |r| {
        check(
            "bm-import-note",
            field(&r, "list") == "true" && field(&r, "note") == "2 bookmarks added, 5 skipped.",
            &r,
        );
    });
    let out = dir().join("bm-export.html");
    let _ = std::fs::remove_file(&out);
    app.bookmarks.test_pick = Some(out);
    overlay_click(app, "#bm-export");
}

/// Step 352: the exported file reads back as the bookmarks, and the list
/// says how many were written.
fn bm_export_check(app: &mut App) {
    let out = dir().join("bm-export.html");
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let back = crate::bookmarks_html::parse(&text);
    let pairs =
        |v: &[crate::bookmarks::Bookmark]| v.iter().map(|b| (b.url.clone(), b.title.clone())).collect::<Vec<_>>();
    let n = app.bookmarks.items().len();
    check(
        "bm-export-writes-all",
        n > 0 && back.dropped == 0 && pairs(&back.items) == pairs(app.bookmarks.items()),
        format!("{} of {n} read back, {} dropped", back.items.len(), back.dropped),
    );
    check(
        "bm-export-escapes",
        text.contains("&lt;/A&gt;&lt;script&gt;") && !text.contains("<script") && text.contains("q=1&amp;r=2"),
        "markup or & left unescaped",
    );
    let want = format!("{n} {} exported.", if n == 1 { "bookmark" } else { "bookmarks" });
    overlay_eval(app, "bm-export-note", bm_note_js(), move |r| {
        check("bm-export-note", field(&r, "list") == "true" && field(&r, "note") == want, &r);
    });
}

/// Step 353: results that were not asked for, and the buttons'
/// commands with the list closed, do nothing. (A step of its own, so the
/// list stays up while step 352's read of its note completes: a script in a
/// hidden webview can answer after the final count.)
fn bm_transfer_guards(app: &mut App) {
    // A result nobody asked for (no transfer under way) is dropped.
    let forged = crate::bookmarks_html::parse("<A HREF=\"https://xb-import-forged.example/\">x</A>");
    app.handle(UserEvent::Ui(
        app.win_id(),
        UiCommand::Bookmark(crate::bookmarks::BookmarkCmd::Transferred(crate::bookmarks_html::Transfer::Read(forged))),
    ));
    check("bm-transfer-ignores-stray-results", !app.bookmarks.contains("https://xb-import-forged.example/"), "added");
    // With the list closed the buttons' commands start nothing. The page
    // takes the focus first, as a click on it would: hiding the focused
    // overlay leaves its blur pending until the next page shows in it, and
    // that blur would close the settings page the next step opens.
    if let Some(v) = app.active_view() {
        let _ = v.focus();
    }
    crate::overlay::close(app);
    app.bookmarks.test_pick = Some(dir().join("bm-import.html"));
    app.handle(UserEvent::Ui(app.win_id(), UiCommand::Bookmark(crate::bookmarks::BookmarkCmd::Import)));
    let idle = !app.bookmarks.transferring() && app.bookmarks.test_pick.is_some();
    app.bookmarks.test_pick = None;
    check("bm-transfer-only-from-the-list", idle, "a transfer started with the list closed");
}

/// Where a key pressed in the window being driven comes from: its strip.
fn here(app: &App) -> Origin {
    Origin::Win(app.win_id())
}

/// A key-down as the native hook sees it: key + modifiers -> `Shortcut::from_key`
/// -> the app's event handler. Returns what the key mapped to.
fn press(app: &mut App, key: u32, mods: Mods) -> Option<Shortcut> {
    let sc = Shortcut::from_key(key, mods)?;
    app.handle(UserEvent::Shortcut(here(app), sc));
    Some(sc)
}

/// Runs `js` in a webview and passes its (string) result to `then` when it
/// completes. Scripts run in submission order, so a read queued before an
/// action sees the state from before it. When there is no view, the script
/// cannot be started or it throws, `then` never runs and check `name` FAILs
/// instead. (A callback WebView2 never calls is caught by `EXPECTED_CHECKS`.)
fn eval(v: Option<&wry::WebView>, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    let Some(v) = v else { return check(name, false, "no webview to run the script in") };
    eval_started(name);
    let started = v.evaluate_script_with_callback(js, move |r| {
        // Every real result is JSON; wry passes "" when the script threw.
        if r.is_empty() {
            check(name, false, "script threw");
        } else {
            then(decode(&r));
        }
        eval_answered(name);
    });
    if let Err(e) = started {
        eval_answered(name);
        check(name, false, format!("script not started: {e}"));
    }
}

/// The names of the scripts started by `eval` whose answer (and the check
/// made from it) has not come yet: a step whose action would end the view
/// they run in (a crash, a navigation away) waits until there are none
/// (`answered`). An answer that never comes is a failed run anyway (its PASS
/// line is missing), and the names say which one it was.
static EVALS_OPEN: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

fn open_evals() -> std::sync::MutexGuard<'static, Vec<&'static str>> {
    // A panic elsewhere must not hide the list: the data is just names.
    EVALS_OPEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn eval_started(name: &'static str) {
    open_evals().push(name);
}

fn eval_answered(name: &'static str) {
    let mut open = open_evals();
    if let Some(i) = open.iter().position(|n| *n == name) {
        open.remove(i);
    }
}

/// Every script `eval` started has been answered.
fn answered() -> bool {
    open_evals().is_empty()
}

/// What the log says about the scripts still unanswered when a gate gives up.
fn unanswered_note() -> String {
    let open = open_evals();
    if open.is_empty() { String::new() } else { format!("; unanswered scripts: {}", open.join(", ")) }
}

fn ui_eval(app: &App, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    eval(Some(&app.win().ui), name, js, then);
}

fn page_eval(app: &App, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    eval(app.win().tabs.active().and_then(|id| app.view(id)), name, js, then);
}

/// `page_eval` without the user gesture `ExecuteScript` lends the page, for a
/// step that then looks at what the page may do without one.
fn quiet_page_eval(app: &App, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    quiet_eval(page_view(app), name, js, then);
}

/// `eval` without the user gesture.
fn quiet_eval(v: Option<&wry::WebView>, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    let Some(v) = v else { return check(name, false, "no webview to run the script in") };
    eval_started(name);
    crate::native::run_without_gesture(v, js, move |value| {
        match value.as_ref().and_then(|v| v.as_str()) {
            Some(r) => then(r.to_owned()),
            None => check(name, false, format!("no string came back: {value:?}")),
        }
        eval_answered(name);
    });
}

/// The same in a web page while a tab of Taser's own (settings) is the shown
/// one: the active page, else the first of the window.
fn web_eval(app: &App, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    eval(app.content_view(), name, js, then);
}

/// Undoes the JSON string encoding of a script result (WebView2 also escapes
/// `<` and `>` as `<`; surrogate pairs are not needed here).
fn decode(raw: &str) -> String {
    let Some(inner) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return raw.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
            }
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Value of `key` in a `a=1;b=2` result string.
fn field<'a>(s: &'a str, key: &str) -> &'a str {
    s.split(';').find_map(|kv| kv.strip_prefix(key)?.strip_prefix('=')).unwrap_or("<missing>")
}

fn num(s: &str, key: &str) -> f64 {
    field(s, key).parse().unwrap_or(f64::NAN)
}

/// Whether the system's app theme is dark, from the same registry value
/// Windows itself uses (`None` if it cannot be read).
fn system_apps_dark() -> Option<bool> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let value = text.split_whitespace().last()?;
    Some(u32::from_str_radix(value.strip_prefix("0x")?, 16).ok()? == 0)
}

fn logical_size(app: &App) -> (f64, f64) {
    let s = app.win().window.inner_size().to_logical::<f64>(app.win().window.scale_factor());
    (s.width, s.height)
}

/// Narrowest width (logical px) the OS lets the user drag the window to, i.e.
/// what `with_min_inner_size` set up, read by asking the window procedure.
fn min_track_width(app: &App) -> f64 {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{MINMAXINFO, SendMessageW, WM_GETMINMAXINFO};
    let mut mmi = MINMAXINFO::default();
    unsafe {
        SendMessageW(
            HWND(app.win().window.hwnd() as _),
            WM_GETMINMAXINFO,
            Some(WPARAM(0)),
            Some(LPARAM(&mut mmi as *mut MINMAXINFO as isize)),
        );
    }
    f64::from(mmi.ptMinTrackSize.x) / app.win().window.scale_factor()
}

/// Sends `cmd` as the strip would; it has to parse (`UiCommand::parse`).
fn send_ui(app: &mut App, cmd: &str) {
    match UiCommand::parse(cmd) {
        Some(c) => app.handle(UserEvent::Ui(app.win_id(), c)),
        None => check("ui-command-parses", false, cmd),
    }
}

fn tab_order(app: &App) -> Vec<TabId> {
    app.win().tabs.ids().collect()
}

fn is_pinned(app: &App, id: TabId) -> bool {
    app.win().tabs.get(id).is_some_and(|t| t.pinned())
}

/// Saves the session now and returns its tabs as written on disk.
fn saved_tabs(app: &mut App) -> Vec<serde_json::Value> {
    crate::session::save(app);
    crate::store::flush(Duration::from_secs(2));
    let path = app.persist.paths().map(|(s, _)| s).unwrap_or_default();
    let file = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    file.and_then(|f| f["tabs"].as_array().cloned()).unwrap_or_default()
}

/// A right-click on a strip tab, as the page sees it.
fn tab_context_menu(app: &App, id: TabId) {
    ui_js(
        app,
        &format!(
            "(() => {{ const t = document.querySelector('[data-id=\"{id}\"]'), r = t.getBoundingClientRect(); \
             t.dispatchEvent(new MouseEvent('contextmenu', {{ bubbles: true, cancelable: true, clientX: r.left + 10, clientY: r.top + 10 }})); }})()"
        ),
    );
}

/// The tab context menu as the overlay shows it.
const TAB_MENU_JS: &str = "(() => { const p = document.getElementById('t-pin'); \
  return `shown=${!document.getElementById('tab-menu').hidden};pin=${p.textContent};\
  close=${!document.getElementById('t-close').hidden};focus=${document.activeElement === p}`; })()";

/// Closes every tab but the first.
fn close_extra_tabs(app: &mut App) {
    let extra: Vec<TabId> = app.win().tabs.ids().skip(1).collect();
    for id in extra {
        app.close_tab(id, true);
    }
}

/// Narrowest width the window may have (`with_min_inner_size` in main.rs).
const MIN_W: f64 = 570.0;

/// Shared JS helpers: `visEl` is true when an element has a box fully inside
/// the viewport and is the topmost thing at its centre (not clipped, not covered).
const VIS_JS: &str = "const q = (id) => document.getElementById(id); \
  const rc = (id) => q(id).getBoundingClientRect(); \
  const visEl = (el) => { if (!el) return false; const b = el.getBoundingClientRect(); \
  if (b.width <= 0 || b.height <= 0 || b.left < 0 || b.right > innerWidth || b.top < 0 || b.bottom > innerHeight) return false; \
  const hit = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2); \
  return hit === el || el.contains(hit); }; \
  const vis = (id) => visEl(q(id)); \
  const chromeIds = ['back','forward','reload','address','new-tab','min','max','close']; \
  const selTab = document.querySelector('[role=tab][aria-selected=true]'); \
  const nt = rc('new-tab'); \
  const drag = document.elementFromPoint(nt.right + 20, 20);";

/// Static facts about the UI strip (layout, chrome, theme).
fn ui_static_js() -> String {
    format!(
        "(() => {{ {VIS_JS} const res = rc('resizer'); \
  return [`strip_h=${{rc('strip').height}}`, `doc_h=${{document.documentElement.clientHeight}}`, \
  `res_h=${{res.height}}`, `res_top=${{res.top}}`, `res_w=${{res.width}}`, `iw=${{innerWidth}}`, \
  `res_hidden=${{q('resizer').hidden}}`, `res_n=${{q('resizer').children.length}}`, \
  `drag_el=${{drag && drag.id}}`, \
  `chrome=${{chromeIds.filter((i) => !vis(i)).join(',') || 'ok'}}`, \
  `sel_vis=${{visEl(selTab)}}`, `sel_w=${{selTab ? selTab.getBoundingClientRect().width : 0}}`, \
  `addr_w=${{rc('address-box').width}}`, \
  `dark=${{matchMedia('(prefers-color-scheme: dark)').matches}}`, \
  `bg=${{getComputedStyle(document.body).backgroundColor}}`].join(';'); }})()"
    )
}

/// Tab strip geometry: overflow of the tab list (it may scroll), the tab zone
/// and the whole strip (they may not), per-tab boxes, the scroll arrows, the
/// "+" button, the active tab and the window chrome. `leak` counts tabs whose
/// middle lies outside the tab list's box yet can be hit there (the list must
/// clip what it scrolls; a tab cut by the list's edge is hit only inside it).
fn tab_strip_js() -> String {
    format!(
        "(() => {{ {VIS_JS} \
  const strip = q('tablist'), zone = q('tabs'), sr = strip.getBoundingClientRect(), zr = zone.getBoundingClientRect(); \
  const tabs = [...strip.querySelectorAll('[role=tab]')]; \
  const rects = tabs.map((e) => e.getBoundingClientRect()); \
  const inside = (a, b) => a.left >= b.left - 0.5 && a.right <= b.right + 0.5; \
  const hitOut = (e, r) => {{ const x = r.left + r.width / 2; if (x >= sr.left && x <= sr.right) return false;   const h = document.elementFromPoint(x, r.top + r.height / 2); return !!h && e.contains(h); }}; \
  const sel = tabs.filter((e) => e.getAttribute('aria-selected') === 'true'); \
  return [`n=${{tabs.length}}`, `cw=${{strip.clientWidth}}`, `over=${{strip.scrollWidth - strip.clientWidth}}`, \
  `zover=${{zone.scrollWidth - zone.clientWidth}}`, `sover=${{q('strip').scrollWidth - q('strip').clientWidth}}`, \
  `minw=${{Math.min(...rects.map((r) => r.width)).toFixed(1)}}`, \
  `leak=${{tabs.filter((e, i) => hitOut(e, rects[i])).length}}`, \
  `ovf=${{zone.hasAttribute('data-overflow')}}`, `arrows=${{vis('tab-left') && vis('tab-right')}}`, \
  `newtab=${{vis('new-tab') && inside(nt, zr)}}`, \
  `win=${{['min', 'max', 'close'].every(vis)}}`, `selected=${{sel.length}}`, \
  `sel_id=${{sel[0] ? sel[0].dataset.id : 'none'}}`, `sel_vis=${{visEl(selTab)}}`, \
  `sel_w=${{selTab ? selTab.getBoundingClientRect().width.toFixed(1) : 0}}`, \
  `drag_el=${{drag && drag.id}}`, `addr_w=${{rc('address-box').width.toFixed(1)}}`, \
  `chrome=${{chromeIds.filter((i) => !vis(i)).join(',') || 'ok'}}`, `iw=${{innerWidth}}`].join(';'); }})()"
    )
}

/// Roving-tabindex, ARIA structure and key handling of the tab list. Keys are
/// dispatched on the tab elements themselves, as a keyboard would.
const TAB_KEYS_JS: &str = "(() => { \
  const list = document.getElementById('tablist'), nt = document.getElementById('new-tab'); \
  const tabs = [...list.querySelectorAll('[role=tab]')]; \
  const sel = tabs.filter((t) => t.getAttribute('aria-selected') === 'true'); \
  const key = (el, k) => { el.focus(); el.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true })); }; \
  const last = tabs.length - 1; \
  const o = [`n=${tabs.length}`, `list_role=${list.getAttribute('role')}`, \
  `tab0=${tabs.filter((t) => t.tabIndex === 0).length}`, \
  `sel_is_tab0=${sel.length === 1 && sel[0].tabIndex === 0}`, \
  `others_m1=${tabs.filter((t) => !sel.includes(t)).every((t) => t.tabIndex === -1)}`, \
  `only_tabs=${[...list.children].every((c) => c.getAttribute('role') === 'tab')}`, \
  `plus_outside=${!list.contains(nt) && !nt.closest('[role=tablist]')}`, \
  `close_btns=${[...list.querySelectorAll('button')].every((b) => b.tabIndex === -1 && b.getAttribute('aria-label') && b.getAttribute('aria-hidden') === 'true')}`, \
  `named=${tabs.every((t) => t.getAttribute('aria-label'))}`]; \
  key(tabs[3], 'ArrowRight'); o.push(`right=${document.activeElement === tabs[4]}`); \
  key(tabs[3], 'ArrowLeft'); o.push(`left=${document.activeElement === tabs[2]}`); \
  key(tabs[5], 'Home'); o.push(`home=${document.activeElement === tabs[0]}`); \
  key(tabs[5], 'End'); o.push(`end=${document.activeElement === tabs[last]}`); \
  key(tabs[last], 'ArrowRight'); o.push(`wrap=${document.activeElement === tabs[0]}`); \
  const sel2 = tabs.filter((t) => t.getAttribute('aria-selected') === 'true'); \
  o.push(`sel_kept=${sel2.length === 1 && sel2[0] === sel[0]}`); \
  return o.join(';'); })()";

/// Mouse reachability of every tab: back to the start with the left arrow,
/// then right-arrow clicks until the end, noting each tab that was visible and
/// on top (`visEl`) at some point. Arrows are clicked as a mouse would (a
/// disabled one ignores the click).
fn reach_js() -> String {
    format!(
        "(() => {{ {VIS_JS} \
  const list = q('tablist'), L = q('tab-left'), R = q('tab-right'); \
  const tabs = [...list.querySelectorAll('[role=tab]')]; \
  const arrows = visEl(L) && visEl(R); \
  for (let i = 0; i < 100 && !L.disabled; i++) L.click(); \
  const start = list.scrollLeft === 0; \
  const seen = new Set(); let clicks = 0; \
  for (;;) {{ tabs.forEach((t, i) => {{ if (visEl(t)) seen.add(i); }}); if (R.disabled || clicks >= 100) break; R.click(); clicks++; }} \
  const end = list.scrollLeft >= list.scrollWidth - list.clientWidth - 1; \
  return `n=${{tabs.length}};seen=${{seen.size}};clicks=${{clicks}};arrows=${{arrows}};start=${{start}};end=${{end}}`; }})()"
    )
}

/// Scrolls the tab list to its end with the right arrow and reports where the
/// last tab and the middle of the list are (for real CDP mouse input).
const SCROLL_END_JS: &str = "(() => { const list = document.getElementById('tablist'), R = document.getElementById('tab-right'); \
  for (let i = 0; i < 100 && !R.disabled; i++) R.click(); \
  const t = list.lastElementChild.getBoundingClientRect(), l = list.getBoundingClientRect(); \
  return `x=${t.left + t.width / 2};y=${t.top + t.height / 2};wx=${l.left + l.width / 2};wy=${l.top + l.height / 2};id=${list.lastElementChild.dataset.id}`; })()";

/// Screen points carried from a script result to a later step (CDP input).
static SPOT: std::sync::Mutex<[f64; 4]> = std::sync::Mutex::new([f64::NAN; 4]);

fn set_spot(p: [f64; 4]) {
    if let Ok(mut s) = SPOT.lock() {
        *s = p;
    }
}

fn spot() -> [f64; 4] {
    SPOT.lock().map(|s| *s).unwrap_or([f64::NAN; 4])
}

/// The tab ids in strip order as the UI shows them.
const UI_ORDER_JS: &str = "[...document.querySelectorAll('#tablist [role=tab]')].map((t) => t.dataset.id).join(',')";

/// A 16x16 PNG icon the favicon test page links to.
const ICON_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAGUlEQVR42mM4oaHxnxLMMGrAqAGjBgwXAwCpMhcfTAD1DwAAAABJRU5ErkJggg==";

/// Two links filling the top of the page: Ctrl+click goes to the first, a
/// middle click to the second.
const LINKS_HTML: &str = "<!doctype html><title>Links</title><body style=\"margin:0\">\
  <a href=\"https://example.com/?bg=ctrl\" style=\"display:block;height:200px\">ctrl</a>\
  <a href=\"https://example.com/?bg=middle\" style=\"display:block;height:200px\">middle</a></body>";

/// A page that starts a quiet tone on its first click (a user gesture).
const AUDIO_HTML: &str = "<!doctype html><title>Audio</title><body style=\"margin:0;height:100vh\"><script>\
  window.__tone = 'idle'; \
  document.addEventListener('mousedown', () => { const c = new AudioContext(); const o = c.createOscillator(), g = c.createGain(); \
  g.gain.value = 0.1; o.connect(g).connect(c.destination); o.start(); window.__ctx = c; \
  c.resume().then(() => { window.__tone = c.state; }); }, { once: true });</script></body>";

/// Tries every inline-code route the CSP must refuse, in whatever document it
/// runs in. Results are read back by `CSP_READ_JS`.
const CSP_PROBE_JS: &str = "(() => { \
  const r = { attr: 'no', script: 'no', evalr: 'no', fetchr: 'pending', viol: [] }; \
  window.__cspProbe = r; \
  document.addEventListener('securitypolicyviolation', (e) => r.viol.push(e.violatedDirective)); \
  const d = document.createElement('div'); d.id = '__csp_probe'; document.body.appendChild(d); \
  d.innerHTML = '<img src=\"data:image/png;base64,AAAA\" onerror=\"window.__cspProbe.attr = \\'ran\\'\">'; \
  const s = document.createElement('script'); s.textContent = 'window.__cspProbe.script = \"ran\"'; d.appendChild(s); \
  try { new Function('window.__cspProbe.evalr = \"ran\"')(); } catch (e) { r.evalr = 'blocked'; } \
  fetch(location.origin + '/js/core.js').then(() => { r.fetchr = 'allowed'; }, () => { r.fetchr = 'blocked'; }); })()";

const CSP_READ_JS: &str = "(() => { const r = window.__cspProbe; const d = document.getElementById('__csp_probe'); \
  if (d) d.remove(); \
  return `attr=${r.attr};script=${r.script};eval=${r.evalr};fetch=${r.fetchr};viol=${r.viol.join(',')}`; })()";

/// What a step waits for before it runs: the state its first check reads
/// has to be there, or the answer is as late as the machine is slow (a
/// fixed wait either fails a busy runner or wastes time on a quick PC). The
/// clock thread asks again every `GATE_POLL` until the gate opens, and runs
/// the step anyway after `GATE_MAX`, so the check reports what it saw.
#[derive(Clone, Copy, Default)]
struct Gate {
    /// A condition on the app's own state.
    app: Option<fn(&App) -> bool>,
    /// A script's answer, asked once the condition above holds.
    script: Option<Script>,
    /// The script runs without the user gesture `ExecuteScript` lends the
    /// page: the step looks at whether the page had one.
    quiet: bool,
}

/// A script run in a view and the answer it must give.
#[derive(Clone, Copy)]
struct Script {
    view: for<'a> fn(&'a App) -> Option<&'a wry::WebView>,
    js: fn() -> String,
    ok: fn(&str) -> bool,
}

impl Gate {
    fn app(f: fn(&App) -> bool) -> Self {
        Self { app: Some(f), script: None, quiet: false }
    }

    fn quiet(self) -> Self {
        Self { quiet: true, ..self }
    }

    fn script(script: Script) -> Self {
        Self { app: None, script: Some(script), quiet: false }
    }

    /// The same condition on the app, and a script's answer as well.
    fn and(self, script: Script) -> Self {
        Self { script: Some(script), ..self }
    }
}

fn page_view(app: &App) -> Option<&wry::WebView> {
    app.win().tabs.active().and_then(|id| app.view(id))
}

fn ui_view(app: &App) -> Option<&wry::WebView> {
    Some(&app.win().ui)
}

fn overlay_view(app: &App) -> Option<&wry::WebView> {
    app.win().overlay.view()
}

/// A web page of the window while a tab of Taser's own may be the shown one:
/// the active page, else the first.
fn web_view(app: &App) -> Option<&wry::WebView> {
    app.content_view()
}

/// The page of the window's settings tab, wherever it is in the strip.
fn settings_view(app: &App) -> Option<&wry::WebView> {
    app.win().tabs.settings_tab().and_then(|id| app.view(id))
}

/// A script for a gate: `js` is run in the active page, and `ok` says
/// whether its answer is the one the step waits for.
fn in_page(js: fn() -> String, ok: fn(&str) -> bool) -> Script {
    Script { view: page_view, js, ok }
}

/// The same, in the strip.
fn in_ui(js: fn() -> String, ok: fn(&str) -> bool) -> Script {
    Script { view: ui_view, js, ok }
}

/// The same, in the overlay's page.
fn in_overlay(js: fn() -> String, ok: fn(&str) -> bool) -> Script {
    Script { view: overlay_view, js, ok }
}

/// The same, in a web page (`web_view`).
fn in_web(js: fn() -> String, ok: fn(&str) -> bool) -> Script {
    Script { view: web_view, js, ok }
}

/// The same, in the settings tab's page.
fn in_settings(js: fn() -> String, ok: fn(&str) -> bool) -> Script {
    Script { view: settings_view, js, ok }
}

/// Tab `id` is on an address that starts with `prefix`, and its load is over.
fn tab_loaded(app: &App, id: TabId, prefix: &str) -> bool {
    app.win().tabs.get(id).is_some_and(|t| t.url.starts_with(prefix) && !t.loading)
}

/// The active tab is on an address that starts with `prefix`, and its load
/// is over (`Loading(false)` came after the navigation's start, which set
/// the address).
fn loaded(app: &App, prefix: &str) -> bool {
    app.win().tabs.active().is_some_and(|id| tab_loaded(app, id, prefix))
}

/// The active tab's load is over.
fn idle(app: &App) -> bool {
    app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| !t.loading)
}

/// The settings tab is the shown tab, and its page is on screen. (Whether the
/// page has drawn the settings is for the gate's script: `SETTINGS_DRAWN_JS`
/// or one that reads a value.)
fn settings_shows(app: &App) -> bool {
    let w = app.win();
    w.tabs.settings_tab().is_some_and(|id| w.tabs.active() == Some(id)) && settings_view(app).is_some_and(visible)
}

/// The window has no settings tab (closed with its own close button's
/// command, as a click on it does).
fn settings_gone(app: &App) -> bool {
    app.win().tabs.settings_tab().is_none()
}

/// Closes the window's settings tab, if it has one.
fn close_settings(app: &mut App) {
    if let Some(id) = app.win().tabs.settings_tab() {
        app.close_tab(id, false);
    }
}

/// The overlay is showing `mode`, and its webview is on screen.
fn overlay_shows(app: &App, mode: Mode) -> bool {
    app.win().overlay.mode == mode && app.win().overlay.view().is_some_and(visible)
}

/// The window's (logical) size is `w` by `h`.
fn window_is(app: &App, w: f64, h: f64) -> bool {
    let (ww, wh) = logical_size(app);
    (ww - w).abs() <= 1.0 && (wh - h).abs() <= 1.0
}

/// The active page and the strip have the bounds of a window `w` wide and
/// `h` high (after a resize, once the app has laid its webviews out).
fn laid_out(app: &App, w: f64, h: f64) -> bool {
    let (_, _, uw, uh) = bounds_of(app, &app.win().ui);
    let Some(v) = page_view(app) else { return false };
    let (_, _, cw, ch) = bounds_of(app, v);
    let ui_h = crate::app::UI_HEIGHT;
    window_is(app, w, h)
        && (uw - w).abs() <= 1.0
        && (uh - ui_h).abs() <= 1.0
        && (cw - w).abs() <= 1.0
        && (ch - (h - ui_h)).abs() <= 1.0
}

/// The active page and the strip fit the window as it is now.
fn laid_out_now(app: &App) -> bool {
    let (w, h) = logical_size(app);
    laid_out(app, w, h)
}

/// The strip's tab list (`tab_strip_js`) after a resize to `width`: the
/// window's size has reached the page and the active tab is in view.
fn strip_settled(r: &str, width: f64) -> bool {
    num(r, "iw") == width && field(r, "sel_vis") == "true" && num(r, "sel_w") >= 24.0
}

/// The active tab.
fn active_tab(app: &App) -> Option<&crate::tabs::Tab> {
    app.win().tabs.active().and_then(|id| app.win().tabs.get(id))
}

/// The active tab is on an address that starts with `prefix`, with `title`,
/// and its load is over. (A new tab starts as not loading and untitled, so
/// the title is what tells its load has been through.)
fn titled(app: &App, prefix: &str, title: &str) -> bool {
    active_tab(app).is_some_and(|t| t.url.starts_with(prefix) && t.title == title && !t.loading)
}

/// Tab `id` is on an address that starts with `prefix`, with `title`, and
/// its load is over.
fn tab_titled(app: &App, id: TabId, prefix: &str, title: &str) -> bool {
    app.win().tabs.get(id).is_some_and(|t| t.url.starts_with(prefix) && t.title == title && !t.loading)
}

/// The `n`th value `SAVED` holds (a count a step took before its action).
fn saved(n: usize) -> Option<u32> {
    SAVED.with(|s| s.borrow().get(n).copied())
}

/// Some tab's address contains `part`.
fn has_tab_with(app: &App, part: &str) -> bool {
    app.win().tabs.ids().any(|id| tab_url(app, id).contains(part))
}

/// The tab `key` names (see `remember`) has `zoom` percent, in the state and
/// in WebView2.
fn zoomed(app: &App, key: &'static str, zoom: u16) -> bool {
    let id = recall(key) as TabId;
    app.win().tabs.get(id).is_some_and(|t| t.zoom == zoom)
        && (native_zoom(app, id) - f64::from(zoom) / 100.0).abs() < 0.001
}

/// The page's answer to a script that reports `m=` (a marker the step before
/// set in the old document) and `nav=` (how this one was loaded): it is a
/// reload.
const RELOAD_JS: &str = "`m=${window.__m};nav=${performance.getEntriesByType('navigation')[0].type}`";

fn reloaded(r: &str) -> bool {
    field(r, "m") == "undefined" && field(r, "nav") == "reload"
}

/// The sound button's state in the strip: `max` attribute and resize handle.
const MAX_STATE_JS: &str =
    "`${document.getElementById('max').hasAttribute('data-max')};${document.getElementById('resizer').hidden}`";

/// How many tabs the strip draws.
const UI_TAB_COUNT_JS: &str = "String(document.querySelectorAll('[role=tab]').length)";

/// The Keyboard Lock probe's answers and the page's width.
const KEYBOARD_LOCK_READ_JS: &str = "`kl=${window.__kl};iframe=${window.__kl2};w=${innerWidth}`";

/// A script's answer that is not "not there yet" (`undefined`, `pending`).
fn answered_with(r: &str) -> bool {
    !r.is_empty() && r != "undefined" && r != "pending"
}

/// The gates of the page-level suites: navigation, tabs, page tools, session.
fn page_gate(n: u32) -> Option<Gate> {
    Some(match n {
        // The "+" button's tab (step 1) is there.
        2 => Gate::app(|app| app.win().tabs.len() == 2),
        // The typed address has loaded, title and all.
        3 => Gate::app(|app| titled(app, "https://example.com", "Example Domain")),
        4 => Gate::app(|app| {
            loaded(app, "https://example.org") && active_tab(app).is_some_and(|t| t.can_back && !t.can_forward)
        }),
        5 => Gate::app(|app| loaded(app, "https://example.com") && active_tab(app).is_some_and(|t| t.can_forward)),
        6 => Gate::app(|app| loaded(app, "https://example.org")),
        8 => Gate::app(|app| active_url(app) == "https://example.org/pushed#frag"),
        // The page of step 8 has loaded, and its own script has run to its
        // end, the late popup included: step 9's script would lend that one
        // a gesture if it came after it.
        9 => Gate::app(|app| active_title(app) == "Hostile, done" && idle(app)),
        // The page of step 9 is written: its link is there to click.
        10 => Gate::script(in_page(|| "String(!!document.getElementById('l'))".to_string(), |r| r == "true")),
        // The click (step 10) opened a tab.
        11 => Gate::app(|app| active_url(app).contains("from=blank")),
        // The tab step 11 saw has loaded (the switches below are timed).
        12 => Gate::app(idle),
        // The resize (step 13) has reached the strip and the pages.
        14 => Gate::app(|app| laid_out(app, 820.0, 520.0)),
        16 => Gate::app(|app| loaded(app, "https://duckduckgo.com/") && active_url(app).contains("rust")),
        // The slow load of step 16 has started: the page is still loading.
        17 => Gate::app(|app| {
            active_url(app).starts_with("https://httpbin.org/delay/8") && active_tab(app).is_some_and(|t| t.loading)
        }),
        // The stop (step 17) has been heard.
        18 => Gate::app(idle),
        // The click on the tab's x (step 19) closed it.
        20 => Gate::app(|app| saved(2).is_some_and(|n| app.win().tabs.len() as u32 + 1 == n)),
        // The window is back at 1200x800 and the strip knows it.
        21 => Gate::app(|app| app.win().tabs.len() == 1 && laid_out(app, 1200.0, 800.0))
            .and(in_ui(|| "String(innerWidth)".to_string(), |r| r == "1200")),
        22 => Gate::app(|app| titled(app, "https://example.com", "Example Domain")),
        // The probe's image has failed (its `onerror` ran) and its fetch is
        // answered, in the page that has no CSP.
        23 => Gate::script(in_page(
            || "(() => { const r = window.__cspProbe; return r ? `${r.attr};${r.fetchr}` : 'none'; })()".to_string(),
            |r| r == "ran;allowed",
        )),
        // The reload (steps 24, 26) has made a new document.
        25 | 27 => Gate::app(idle).and(in_page(|| RELOAD_JS.to_string(), reloaded)),
        28 => Gate::app(|app| loaded(app, "https://example.org") && active_tab(app).is_some_and(|t| t.can_back)),
        29 => Gate::app(|app| loaded(app, "https://example.com") && active_tab(app).is_some_and(|t| t.can_forward)),
        30 => Gate::app(|app| loaded(app, "https://example.org")),
        31 => Gate::app(|app| active_url(app) == "https://example.org/p2"),
        // The refused navigation (step 32) has been refused, and the page's
        // update has arrived.
        33 => Gate::app(|app| active_url(app) == "https://example.org/p2b")
            .and(in_ui(|| "String(window.__blocked)".to_string(), |r| r == "true")),
        // The strip has heard that the address is wanted.
        34 => Gate::script(in_ui(
            || "document.activeElement ? document.activeElement.id : 'none'".to_string(),
            |r| r == "address",
        )),
        36 => Gate::app(|app| active_url(app).ends_with("/p3")),
        // The page with six buttons is up.
        37 => Gate::app(idle)
            .and(in_page(|| "String(document.querySelectorAll('button').length)".to_string(), |r| r == "6")),
        // The five clicks reached the page.
        38 => Gate::script(in_page(|| "String(window.__c)".to_string(), |r| r == "5")),
        // The sixth click opened its tab.
        39 => Gate::app(|app| active_url(app).contains("from=window-open")),
        41 => Gate::app(|app| active_title(app).starts_with("<img")),
        // The strip lists the 30 tabs and has the active one in view.
        43 => Gate::script(in_ui(tab_strip_js, |r| {
            strip_settled(r, 1200.0) && num(r, "n") == 30.0 && num(r, "selected") == 1.0
        })),
        // The three UI messages of step 45 (middle click, Enter, Delete) were
        // heard: 30 tabs, one closed by each of two.
        46 => Gate::app(|app| {
            app.win().tabs.len() == 28
                && app.win().views.len() == 28
                && app.win().tabs.active() == Some(recall("enter") as TabId)
        }),
        // The Delete on an inactive tab closed it, and the strip has drawn it.
        47 => Gate::app(|app| app.win().tabs.len() == 27 && app.win().views.len() == 27)
            .and(in_ui(|| UI_TAB_COUNT_JS.to_string(), |r| r == "27")),
        // The Delete on the active tab closed it, and the strip has drawn it.
        48 => Gate::app(|app| app.win().tabs.len() == 26 && app.win().views.len() == 26)
            .and(in_ui(|| UI_TAB_COUNT_JS.to_string(), |r| r == "26")),
        // The points the step before measured (its script has answered) are there.
        49 | 72 | 75 | 77 => Gate::app(|_| answered()),
        // The click on the far tab (step 49) was heard.
        50 => Gate::app(|app| app.win().tabs.active() == Some(recall("far") as TabId)),
        // The wheel (step 50) scrolled the list back from its end.
        51 => Gate::script(in_ui(
            || {
                "(() => { const l = document.getElementById('tablist'); return `sl=${l.scrollLeft};max=${l.scrollWidth - l.clientWidth}`; })()"
                    .to_string()
            },
            |r| num(r, "max") > 0.0 && num(r, "sl") < num(r, "max") - 100.0,
        )),
        // The window is 1200x800 again with one tab, and the strip shows it.
        52 => Gate::app(|app| app.win().tabs.len() == 1 && app.win().views.len() == 1 && laid_out(app, 1200.0, 800.0))
            .and(in_ui(tab_strip_js, |r| {
                num(r, "n") == 1.0 && num(r, "selected") == 1.0 && num(r, "over") <= 0.0 && num(r, "iw") == 1200.0
            })),
        // The button (step 52) maximized the window, and the strip shows it.
        53 => Gate::app(|app| app.win().window.is_maximized() && laid_out_now(app))
            .and(in_ui(|| MAX_STATE_JS.to_string(), |r| r == "true;true")),
        // The button (step 53) restored the window, to the size it had.
        54 => Gate::app(|app| {
            let size = app.win().window.inner_size();
            !app.win().window.is_maximized()
                && laid_out_now(app)
                && (i64::from(size.width) - recall("w")).abs() <= 2
                && (i64::from(size.height) - recall("h")).abs() <= 2
        })
        .and(in_ui(|| MAX_STATE_JS.to_string(), |r| r == "false;false")),
        55 => Gate::app(|app| app.win().window.is_maximized()),
        56 => Gate::app(|app| !app.win().window.is_maximized()),
        57 => Gate::app(|app| app.win().window.is_minimized()),
        58 => Gate::app(|app| !app.win().window.is_minimized()),
        // The strip is at the minimum width, with everything in it.
        59 => Gate::script(in_ui(ui_static_js, |r| {
            num(r, "iw") == MIN_W
                && field(r, "chrome") == "ok"
                && field(r, "sel_vis") == "true"
                && num(r, "sel_w") >= 24.0
                && num(r, "addr_w") >= 100.0
        })),
        // The page's `play()` has been answered.
        61 => Gate::script(in_page(|| "String(window.__ap)".to_string(), answered_with)),
        // The popup (step 61) is open and has its title.
        62 => Gate::app(|app| active_url(app).contains("from=close") && active_title(app) == "Example Domain"),
        63 => Gate::app(|app| active_title(app) == "Renamed page"),
        // `window.close()` (step 63) closed the popup, its window with it.
        64 => Gate::app(|app| {
            let popup = recall("popup") as TabId;
            app.win().tabs.get(popup).is_none()
                && app.view(popup).is_none()
                && host_windows(app) == app.win().views.len() + 1 + usize::from(app.win().overlay.view().is_some())
        }),
        // The page of step 65 has loaded; its timer (300 ms) is the wait.
        66 => Gate::app(|app| active_title(app) == "Frames" && idle(app)),
        // The renderer's crash (step 66) was reported, and every script
        // that was asked of it has answered.
        67 => Gate::app(|app| answered() && app.win().tabs.get(recall("crashed") as TabId).is_some_and(|t| !t.loading)),
        // The UI's crash (step 67) was reported, it has loaded again and
        // drawn the tabs.
        68 => Gate::app(|app| app.win().ui_ready).and(in_ui(tab_strip_js, |r| {
            num(r, "n") == recall("ui-tabs") as f64 && field(r, "sel_id") == recall("ui-active").to_string()
        })),
        // The page of step 69 has loaded.
        70 => {
            Gate::app(|app| tab_titled(app, recall("sd") as TabId, "https://example.com/?reopen=1", "Example Domain"))
        }
        // The page's icon has reached the tab and the strip has drawn it, in
        // the order step 70 moved the tabs to.
        71 => Gate::app(|app| {
            let [a, b, c, d] = ["sa", "sb", "sc", "sd"].map(|k| recall(k) as TabId);
            order(app) == [b, c, d, a] && app.win().tabs.get(d).is_some_and(|t| t.favicon.is_some())
        })
        .and(in_ui(
            || {
                format!(
                    "[{UI_ORDER_JS}, (() => {{ const i = document.querySelector('[data-id=\"{}\"] img.icon'); \
                     return !!i && !!i.getAttribute('src') && i.naturalWidth > 0; }})()].join('|')",
                    recall("sd")
                )
            },
            |r| {
                let [a, b, c, d] = ["sa", "sb", "sc", "sd"].map(|k| recall(k) as TabId);
                r == format!("{}|true", ids_csv(&[b, c, d, a]))
            },
        )),
        // The drag (step 72) dropped the tab.
        73 => Gate::app(|app| {
            let [a, b, c, d] = ["sa", "sb", "sc", "sd"].map(|k| recall(k) as TabId);
            order(app) == [c, d, a, b]
        }),
        // The 570 px window has reached the strip, with eight narrow tabs.
        74 => Gate::script(in_ui(
            || {
                format!(
                    "(() => {{ const d = document.querySelector('[data-id=\"{}\"]'), l = document.getElementById('tablist'); \
                     return `iw=${{innerWidth}};n=${{document.querySelectorAll('[role=tab]').length}};\
                     w=${{d ? d.getBoundingClientRect().width : 999}};fits=${{l.scrollWidth <= l.clientWidth}}`; }})()",
                    recall("sd")
                )
            },
            |r| num(r, "iw") == 570.0 && num(r, "n") == 8.0 && num(r, "w") < 52.0 && field(r, "fits") == "true",
        )),
        // The drag from the icon (step 75) dropped the tab.
        76 => Gate::app(|app| {
            let [a, b, c, d, e, f, g, h] = ["sa", "sb", "sc", "sd", "se", "sf", "sg", "sh"].map(|k| recall(k) as TabId);
            order(app) == [c, a, b, d, e, f, g, h]
        }),
        // The strip shows the held drag: the tab first, marked.
        78 => Gate::script(in_ui(
            || format!("`order=${{{UI_ORDER_JS}}};dragging=${{document.querySelectorAll('[data-dragging]').length}}`"),
            |r| {
                let [a, c] = ["sa", "sc"].map(|k| recall(k) as TabId);
                field(r, "order").starts_with(&format!("{a},{c},")) && field(r, "dragging") == "1"
            },
        )),
        // The Escape (step 78) cancelled the drag: the strip is as it was.
        79 => Gate::script(in_ui(
            || format!("`order=${{{UI_ORDER_JS}}};dragging=${{document.querySelectorAll('[data-dragging]').length}}`"),
            |r| {
                let [a, b, c, d, e, f, g, h] =
                    ["sa", "sb", "sc", "sd", "se", "sf", "sg", "sh"].map(|k| recall(k) as TabId);
                field(r, "order") == ids_csv(&[c, a, b, d, e, f, g, h]) && field(r, "dragging") == "0"
            },
        )),
        // The next page of the tab (step 79) has loaded, with no icon.
        80 => Gate::app(|app| {
            let d = recall("sd") as TabId;
            app.win().tabs.get(d).is_some_and(|t| t.url.contains("icon=none") && !t.loading && t.favicon.is_none())
        }),
        // The reopened tab has loaded.
        81 => Gate::app(|app| {
            let back = recall("reopened") as TabId;
            app.win().tabs.active() == Some(back) && tab_titled(app, back, "https://example.com/", "Example Domain")
        }),
        // The page of step 81 has loaded.
        82 => Gate::app(|app| active_title(app) == "Links" && idle(app)),
        // The Ctrl+click and the middle click opened their tabs.
        83 => Gate::app(|app| has_tab_with(app, "bg=ctrl")),
        84 => Gate::app(|app| has_tab_with(app, "bg=middle")),
        // The sound button's click (step 84) muted the tab, and the page
        // of step 84 has loaded.
        85 => Gate::app(|app| {
            let opener = recall("opener") as TabId;
            tab_titled(app, opener, "", "Audio")
                && app.win().tabs.get(opener).is_some_and(|t| t.muted)
                && app.view(opener).is_some_and(is_muted)
        }),
        // The page's tone is playing: WebView2 has said so.
        86 => Gate::app(|app| app.win().tabs.get(recall("opener") as TabId).is_some_and(|t| t.audible && t.muted)),
        // The narrowest strip has 30 tabs, and has marked the playing one.
        87 => Gate::app(|app| {
            let opener = recall("opener") as TabId;
            app.win().tabs.len() == 30
                && app.win().tabs.active() != Some(opener)
                && app.win().tabs.get(opener).is_some_and(|t| t.audible)
        })
        .and(in_ui(tab_strip_js, |r| strip_settled(r, MIN_W) && num(r, "n") == 30.0)),
        // Page tools: one tab, in a window of 1200x800.
        88 => Gate::app(|app| app.win().tabs.len() == 1 && laid_out(app, 1200.0, 800.0)),
        89 => Gate::app(|app| titled(app, "https://example.com/", "Example Domain")),
        // The zoom (step 89) has reached the page, and the Keyboard Lock
        // probe has been answered.
        90 => Gate::app(|app| zoomed(app, "zoom-a", 110)).and(in_page(
            || KEYBOARD_LOCK_READ_JS.to_string(),
            |r| {
                answered_with(field(r, "kl"))
                    && answered_with(field(r, "iframe"))
                    && (num(r, "w") - 1200.0 / 1.1).abs() <= 2.0
            },
        )),
        // The second tab has loaded.
        91 => Gate::app(|app| {
            tab_titled(app, recall("zoom-b") as TabId, "https://example.com/?second-tab", "Example Domain")
        }),
        92 => Gate::app(|app| tab_loaded(app, recall("zoom-a") as TabId, "https://example.org/")),
        // Ctrl+0 (step 92) reached the page, and so did Ctrl+NumPad- (step 93).
        93 => Gate::app(|app| zoomed(app, "zoom-a", 100)),
        94 => Gate::app(|app| zoomed(app, "zoom-a", 90)),
        // The click on the indicator (step 94) reset the zoom.
        95 => Gate::app(|app| zoomed(app, "zoom-a", 100)),
        // Esc (step 105) reached the page: it left full screen and said how.
        106 => Gate::app(|app| {
            let page = app.win().tabs.get(recall("zoom-a") as TabId);
            !app.win().fullscreen.on() && page.is_some_and(|t| t.title.starts_with("Left, "))
        }),
        // What the second tab's session wrote has landed (step 138).
        138 => Gate::app(|app| {
            let before = recall("tabs-before-ipc");
            app.win().tabs.len() as i64 == before + 1 && active_url(app).starts_with("https://example.com/?ipc=1")
        }),
        // The empty payload (step 138) brought the window back.
        139 => Gate::app(|app| !app.win().window.is_minimized() && app.win().window.is_visible()),
        // The debounced save has written the IPC tab.
        140 => Gate::app(|app| {
            let (session, _) = app.persist.paths().unwrap_or_default();
            std::fs::read_to_string(session).is_ok_and(|s| s.contains("ipc=1"))
        }),
        // The restored tab, and what the page says it is.
        141 => Gate::app(|app| {
            let id = recall("restored-1") as TabId;
            app.win().tabs.get(id).is_some_and(|t| t.url.starts_with("https://example.com/?r=1") && !t.loading)
        })
        .and(in_page(
            || "`${document.readyState};${location.href}`".to_string(),
            |r| r.starts_with("complete;https://example.com/?r=1"),
        )),
        // The lazy tab has its view now, and has loaded.
        142 => Gate::app(|app| {
            let id = recall("restored-2") as TabId;
            app.win().tabs.get(id).is_some_and(|t| t.url.starts_with("https://example.com/?r=2") && !t.loading)
        })
        .and(in_page(
            || "`${document.readyState};${location.href}`".to_string(),
            |r| r.starts_with("complete;https://example.com/?r=2"),
        )),
        // The second process has ended, and its address is open here.
        144 => Gate::app(|app| second_start_done() && active_url(app).starts_with("https://example.com/?second=1")),
        _ => return None,
    })
}

/// The second start's watchdog has ended (step 143 started it).
fn second_start_done() -> bool {
    SECOND_START.with(|c| {
        let h = c.take();
        let done = h.as_ref().is_none_or(|h| h.is_finished());
        c.set(h);
        done
    })
}

/// What the overlay's suggestion list shows: its row count and first row.
const SUGGEST_FIRST_JS: &str = "(() => { const s = document.querySelector('#suggest li:not([data-search]) span'); \
    return `rows=${document.querySelectorAll('#suggest li:not([data-search])').length};first=${s ? s.textContent : ''}`; })()";

/// A bookmark list as the overlay has it drawn.
const BM_LIST_JS: &str = "`rows=${document.querySelectorAll('#bm-rows li').length};el=${document.activeElement.id};\
    focus=${document.hasFocus()};edit=${document.getElementById('bm-edit').hidden};q=${document.getElementById('bm-search').value}`";

/// The bookmark editor as the overlay has it drawn.
const BM_EDITOR_JS: &str = "`shown=${!document.getElementById('bm-edit').hidden};el=${document.activeElement.id};\
    focus=${document.hasFocus()};edit=${document.getElementById('bm-heading').textContent.includes('Edit')}`";

/// The menu item that has the focus.
const MENU_ACTIVE_JS: &str = "document.activeElement.dataset.item || 'none'";

/// What the settings page shows of the settings it was opened with.
const SETTINGS_SHOWN_JS: &str = "(() => { const e = document.querySelector('input[name=s-engine]:checked'); \
    return e ? e.value : 'none'; })()";

/// The settings of step 199's changes have reached the app and WebView2:
/// the engine, the start-up page, autofill in every view, the tracking
/// level and the download folder.
fn settings_changed(app: &App) -> bool {
    use crate::settings::{Engine, Startup, Tracking};
    let s = &app.settings.value;
    let folder = app.win().views.first().and_then(|(_, v)| crate::native::download_folder(v)).unwrap_or_default();
    s.engine == Engine::Google
        && s.startup == Startup::Blank
        && s.tracking == Tracking::Strict
        && s.download_dir == dir().join("dl").to_string_lossy()
        && app.content_view().and_then(crate::native::tracking) == Some(3)
        && app.win().page_views().all(|(_, v)| crate::native::content_settings(v) == Some((false, false)))
        && std::path::Path::new(&folder).ends_with("dl")
}

/// The settings are the defaults again (step 208), in WebView2 too, and the
/// clearing of browsing data it asked for is done.
fn settings_default(app: &App) -> bool {
    use crate::settings::{Engine, Startup, Tracking};
    let s = &app.settings.value;
    s.engine == Engine::DuckDuckGo
        && s.startup == Startup::Last
        && s.autofill
        && s.download_dir.is_empty()
        && s.tracking == Tracking::Balanced
        && app.content_view().and_then(crate::native::tracking) == Some(2)
        && app.win().page_views().all(|(_, v)| crate::native::content_settings(v) == Some((true, false)))
        && app.win().overlay.cleared == Some(true)
}

/// The downloads flyout of the active tab is open.
fn flyout_open(app: &App) -> bool {
    app.content_view().is_some_and(crate::native::downloads_open)
}

/// The gates of the overlay suite: history, bookmarks, menu, settings,
/// downloads.
fn overlay_gate(n: u32) -> Option<Gate> {
    Some(match n {
        // The first visit (step 145) has loaded.
        146 => Gate::app(|app| titled(app, "https://example.com/?h=1", "Example Domain")),
        // Both visits are in the history, with their titles.
        147 => Gate::app(|app| {
            let (rows, _) = app.history.list("example.com/?h=");
            let has = |q: &str| rows.iter().any(|e| e.u.starts_with(q) && e.t == "Example Domain");
            titled(app, "https://example.com/?h=2", "Example Domain")
                && has("https://example.com/?h=1")
                && has("https://example.com/?h=2")
        }),
        // The overlay is up with the one row (the first show builds it).
        148 => Gate::app(|app| overlay_shows(app, Mode::Suggest)).and(in_overlay(
            || SUGGEST_FIRST_JS.to_string(),
            |r| field(r, "rows") == "1" && field(r, "first").starts_with("https://example.com/?h=1"),
        )),
        // The Down (step 148) was heard: the row is marked.
        149 => Gate::script(in_overlay(
            || "`${document.querySelector('#suggest li').hasAttribute('data-sel')}`".to_string(),
            |r| r == "true",
        )),
        // The Enter (step 149) loaded the address, and closed the list.
        150 => Gate::app(|app| titled(app, "https://example.com/?h=1", "Example Domain") && overlay_closed(app)),
        151 | 153 | 155 | 157 => Gate::app(|app| overlay_shows(app, Mode::Suggest)),
        152 | 158 => Gate::app(overlay_closed),
        // The address of step 155 has loaded.
        156 => Gate::app(|app| titled(app, "https://example.com/?h=3", "Example Domain")),
        // Fullscreen (step 158) is on: the window has the screen.
        159 => Gate::app(|app| app.win().fullscreen.on() && fullscreen_layout(app).is_ok()),
        // The history list is up, drawn, focused, and the window is back.
        160 => Gate::app(|app| {
            !app.win().fullscreen.on() && app.win().window.fullscreen().is_none() && overlay_shows(app, Mode::History) && laid_out_now(app)
        })
        .and(in_overlay(
            || {
                "`rows=${document.querySelectorAll('#h-list li').length};el=${document.activeElement.id};focus=${document.hasFocus()}`"
                    .to_string()
            },
            |r| num(r, "rows") >= 3.0 && field(r, "el") == "h-search" && field(r, "focus") == "true",
        )),
        // The delete (step 160) was heard.
        161 => Gate::app(|app| app.history.pages() as i64 == recall("history-pages") - 1),
        162 => Gate::app(|app| app.history.pages() == 0 && app.closed.len() == 0),
        // The clearing of browsing data (step 162) is done.
        163 => Gate::app(|app| app.win().overlay.cleared == Some(true)),
        // The list is closed and the page, reloaded, is a new document.
        164 => Gate::app(|app| overlay_closed(app) && idle(app))
            .and(in_page(|| "String(window.__r)".to_string(), |r| r == "undefined")),
        165 => Gate::app(idle),
        // The editor (Ctrl+D) is up, drawn, with the title focused.
        166 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks)).and(in_overlay(
            || BM_EDITOR_JS.to_string(),
            |r| field(r, "shown") == "true" && field(r, "el") == "bm-title" && field(r, "focus") == "true",
        )),
        // The Enter (step 166) saved the title and closed the editor.
        167 => Gate::app(|app| overlay_closed(app) && app.bookmarks.items().iter().any(|b| b.title == "Zebra Corner")),
        // The editor for a bookmarked page: Remove has the focus.
        168 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks)).and(in_overlay(
            || BM_EDITOR_JS.to_string(),
            |r| field(r, "el") == "bm-remove" && field(r, "edit") == "true" && field(r, "focus") == "true",
        )),
        169 => Gate::app(|app| overlay_closed(app) && !app.bookmarks.contains(&page_url(app))),
        // The star (step 169) added the page and the editor is up.
        170 => Gate::app(|app| app.bookmarks.contains(&page_url(app)) && overlay_shows(app, Mode::Bookmarks))
            .and(in_overlay(|| BM_EDITOR_JS.to_string(), |r| field(r, "shown") == "true" && field(r, "el") == "bm-title")),
        171 => Gate::app(overlay_closed),
        // The list is up: three rows, the search box focused.
        172 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks)).and(in_overlay(
            || BM_LIST_JS.to_string(),
            |r| num(r, "rows") == 3.0 && field(r, "el") == "bm-search" && field(r, "focus") == "true" && field(r, "edit") == "true",
        )),
        // The filter (step 172) is applied.
        173 => Gate::script(in_overlay(|| BM_LIST_JS.to_string(), |r| num(r, "rows") == 1.0 && field(r, "q") == "zebra")),
        // The Ctrl+click (step 173) opened the bookmark in a new tab.
        174 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("bm-tabs") + 1
                && active_url(app).starts_with("https://example.com/?bm=zebra")
                && overlay_closed(app)
        }),
        // The list is open again, unfiltered.
        175 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks))
            .and(in_overlay(|| BM_LIST_JS.to_string(), |r| num(r, "rows") == 3.0 && field(r, "q").is_empty())),
        176 => Gate::script(in_overlay(|| BM_LIST_JS.to_string(), |r| num(r, "rows") == 1.0 && field(r, "q") == "alpha")),
        // The click (step 176) opened it in the active tab.
        177 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("bm-tabs") + 1
                && active_url(app).starts_with("https://example.com/?bm=alpha")
                && overlay_closed(app)
        }),
        // The list is open again, with its three rows.
        178 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks))
            .and(in_overlay(|| BM_LIST_JS.to_string(), |r| num(r, "rows") == 3.0)),
        // The delete (step 178) was heard, and the list is drawn again.
        179 => Gate::app(|app| !app.bookmarks.contains("https://example.com/?bm=alpha") && app.win().overlay.mode == Mode::Bookmarks)
            .and(in_overlay(|| BM_LIST_JS.to_string(), |r| num(r, "rows") == 2.0 && field(r, "el") == "bm-search")),
        180 => Gate::app(overlay_closed),
        // The suggestion for the bookmark is drawn.
        181 => Gate::app(|app| overlay_shows(app, Mode::Suggest)).and(in_overlay(
            || {
                "(() => { const s = document.querySelector('#suggest li:not([data-search]) span:not([role])'); \
                 return `rows=${document.querySelectorAll('#suggest li:not([data-search])').length};star=${document.querySelectorAll('#suggest li span[role=img]').length};\
                 first=${s ? s.textContent : ''}`; })()"
                    .to_string()
            },
            |r| field(r, "rows") == "1" && field(r, "star") == "1" && field(r, "first").ends_with("?bm=zebra"),
        )),
        182 => Gate::app(overlay_closed),
        // The editor (Ctrl+D) is up; the page's messages come to nothing.
        183 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks)),
        // The extra tab is closed and the page is the only one.
        184 => Gate::app(|app| overlay_closed(app) && app.win().tabs.len() == 1 && idle(app)),
        // The menu is up, with the focus on its first item.
        185 => Gate::app(|app| overlay_shows(app, Mode::Menu)).and(in_overlay(|| MENU_ACTIVE_JS.to_string(), |r| r == "new-tab")),
        186 => Gate::script(in_overlay(|| MENU_ACTIVE_JS.to_string(), |r| r == "new-window")),
        187 => Gate::script(in_overlay(|| MENU_ACTIVE_JS.to_string(), |r| r == "exit")),
        // The menu is closed and the page has the keys again.
        188 => Gate::app(overlay_closed).and(in_page(|| "document.hasFocus()".to_string(), |r| r == "true")),
        189 | 193 | 196 | 198 => Gate::app(|app| overlay_shows(app, Mode::Menu)),
        // The menu's zoom (step 189) has reached the tab, and the menu says so.
        190 => Gate::app(|app| i64::from(tab_zoom(app)) > recall("zoom-before") && app.win().overlay.mode == Mode::Menu)
            .and(in_overlay(|| "document.getElementById('m-zoom').textContent".to_string(), |r| r != "100%")),
        191 => Gate::app(|app| tab_zoom(app) == 100 && app.win().overlay.mode == Mode::Menu),
        // The menu's item (Find, Downloads, Print, Esc) closed the menu.
        192 | 195 | 210 | 211 => Gate::app(overlay_closed),
        194 => Gate::app(|app| overlay_shows(app, Mode::History)),
        197 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks)),
        // The settings page is up in its tab, with the settings it was opened with.
        199 => Gate::app(settings_shows).and(in_settings(
            || {
                "['s-https', 's-strip', 's-gpc', 's-updates'].map((id) => `${id}=${document.getElementById(id)?.checked}`).join(';')"
                    .to_string()
            },
            |r| ["s-https", "s-strip", "s-gpc", "s-updates"].iter().all(|k| field(r, k) == "true"),
        )),
        // The page's changes (step 199) have reached the app and WebView2.
        200 => Gate::app(settings_changed),
        // The settings tab is closed, the new tab is up, and the tracking
        // level has reached the profile.
        202 => Gate::app(|app| {
            settings_gone(app)
                && app.win().tabs.len() == 2
                && app.settings.value.tracking == crate::settings::Tracking::Off
                && app.content_view().and_then(crate::native::tracking) == Some(0)
        }),
        // The download (step 202) is done and the strip shows its button (a
        // plain file leaves WebView2's flyout shut).
        203 => Gate::app(|app| app.downloads.completed == 1 && app.downloads.active == 0)
            .and(in_ui(|| "String(!document.getElementById('downloads-btn').hidden)".to_string(), |r| r == "true")),
        // Ctrl+J (step 203) and the menu item (step 205) opened the downloads page, drawn.
        204 | 206 => Gate::app(|app| overlay_shows(app, Mode::Downloads) && answered()),
        // Ctrl+J (steps 204 and 206) closed it again.
        205 | 207 => Gate::app(overlay_closed),
        // The flyout is closed and the settings page shows the settings it was
        // opened with (its choices are clicked next).
        208 => Gate::app(|app| !flyout_open(app) && settings_shows(app))
            .and(in_settings(|| SETTINGS_SHOWN_JS.to_string(), |r| r == "google")),
        209 => Gate::app(settings_default),
        _ => return None,
    })
}

/// What the Extensions page says after a check from its button: its title,
/// the status line, the button, and the last error under the row of
/// extension `__ID__` and on top. (The status's `;` comes back as `|`, as
/// `field` splits on `;`.)
const CHECK_PAGE_JS: &str = "(() => { const g = (i) => document.getElementById(i), row = document.querySelector('#x-list li[data-id=\"__ID__\"] > p.text-danger'); \
    return `title=${g('xp-title').textContent};status=${g('x-status').textContent.replace(/;/g, '|')};button=${g('x-check').disabled};row=${row ? row.textContent : ''};top=${g('x-error').hidden}`; })()";

/// The page of the ad round, as the script that marks it leaves it.
const EXT_ROUND_JS: &str = "(() => { const d = document.documentElement.dataset; return `ext=${d.xbext || ''};ok=${d.ok || ''};ad=${d.ad || ''};url=${location.href}`; })()";

/// Round `n` of the ad page is loaded and has been through its scripts: the
/// one that always loads has run, the content script marked it (if the
/// extension is `on`), and the ad script ran only if it is not.
fn ext_round(r: &str, n: u32, on: bool) -> bool {
    field(r, "ok") == "1"
        && field(r, "ext") == if on { "1" } else { "" }
        && field(r, "ad") == if on { "" } else { "1" }
        && field(r, "url").ends_with(&format!("n={n}"))
}

/// The ad page of round `n` is the active page and its load is over.
fn ext_loaded(app: &App, n: u32) -> bool {
    active_url(app) == format!("http://127.0.0.1:{}/ext?n={n}", recall("ext-port")) && idle(app)
}

/// The operation `ext-op` names has ended.
fn ext_done(app: &App) -> bool {
    ext_outcome(app, "ext-op").is_some()
}

/// The self-test extension is `on`, as the app and the Extensions page have
/// it (the page is the one open), and in the tabs' list.
fn ext_is(app: &App, on: bool) -> bool {
    let rec = app.extensions.records().iter().find(|e| e.id == EXT_ID).map(|e| e.enabled);
    let listed = app.extensions.list().iter().find(|l| l.id == EXT_ID).map(|l| l.enabled);
    rec == Some(on)
        && listed == Some(on)
        && crate::ext_ui::allowed().iter().any(|a| a == EXT_ID) == on
        && app.win().overlay.mode == Mode::Extensions
}

/// The update steps' extension has `version` (and is on), its folder is the
/// version's, and no job is running.
fn updated_to(app: &App, version: &str) -> bool {
    let id = update_id();
    app.extensions.records().iter().find(|e| e.id == id).is_some_and(|e| e.version == version && e.enabled)
        && app.webstore.busy_with().is_none()
}

/// The store has been asked for `address` (the fake store records it).
fn store_asked(address: &str) -> bool {
    crate::webstore::fake::asked().iter().any(|u| u == address)
}

/// The store has been asked something since `upd-asked` was taken.
fn store_asked_since() -> bool {
    crate::webstore::fake::asked().len() as i64 > recall("upd-asked")
}

/// The question about the update steps' extension is up (`STORE_ASK_JS`
/// says what it asks).
fn question_up(app: &App) -> bool {
    app.win().overlay.mode == Mode::Store
        && app.win().overlay.view().is_some_and(visible)
        && app.webstore.busy_with() == Some(update_id().as_str())
}

/// The gates of the extensions suite: install, enable, disable, remove,
/// the popup, first-run and store updates.
fn extension_gate(n: u32) -> Option<Gate> {
    use crate::firstrun::{Run, State, fake};
    Some(match n {
        // The newer version (step 258) is in.
        259 | 261 | 263 => Gate::app(ext_done),
        // The page of round 1 has loaded and been through its scripts.
        260 => Gate::app(|app| ext_loaded(app, 1))
            .and(in_page(|| EXT_ROUND_JS.to_string(), |r| ext_round(r, 1, true))),
        262 => Gate::app(|app| ext_loaded(app, 2))
            .and(in_page(|| EXT_ROUND_JS.to_string(), |r| ext_round(r, 2, false))),
        264 => Gate::app(|app| ext_loaded(app, 3))
            .and(in_page(|| EXT_ROUND_JS.to_string(), |r| ext_round(r, 3, true))),
        // The menu (the button's click) is up, drawn.
        265 => Gate::app(|app| overlay_shows(app, Mode::Menu)).and(in_overlay(
            || "String(!!document.querySelector('[data-item=\"extensions\"]'))".to_string(),
            |r| r == "true",
        )),
        // The Extensions page is up with its one row, on and idle, the
        // strip's button shows and the tabs may open its pages.
        266 => Gate::app(|app| ext_is(app, true)).and(in_overlay(
            || EXT_ROW_JS.to_string(),
            |r| {
                field(r, "rows") == "1" && field(r, "id") == EXT_ID && field(r, "on") == "true" && field(r, "busy") == "false"
            },
        )),
        // The switch (step 266) turned the extension off; the row says so.
        267 => Gate::app(|app| ext_is(app, false)).and(in_overlay(
            || EXT_ROW_JS.to_string(),
            |r| field(r, "on") == "false" && field(r, "options") == "false" && field(r, "busy") == "false" && field(r, "state").is_empty(),
        )),
        269 => Gate::app(|app| ext_is(app, true)).and(in_overlay(
            || EXT_ROW_JS.to_string(),
            |r| field(r, "on") == "true" && field(r, "options") == "true" && field(r, "busy") == "false",
        )),
        // The options page is open in a new tab, loaded.
        270 => Gate::app(|app| {
            app.win().overlay.mode == Mode::Hidden
                && app.win().tabs.len() as i64 == recall("tabs-before-options") + 1
                && titled(app, &format!("chrome-extension://{EXT_ID}/options.html"), "XB Options")
        }),
        // The ad page of step 271 has loaded, and the strip's button has
        // opened its list (a script waits 700 ms before the click).
        272 => Gate::app(|app| ext_loaded(app, 9) && overlay_shows(app, Mode::ExtActions)).and(in_overlay(
            || {
                "(() => { const b = document.querySelectorAll('#ext-actions button'); return `rows=${b.length};id=${b[0] && b[0].dataset.id};focus=${document.activeElement === b[0]}`; })()"
                    .to_string()
            },
            |r| field(r, "rows") == "1" && field(r, "id") == EXT_ID && field(r, "focus") == "true",
        )),
        // The popup has opened, asked for its tab and been answered, and has
        // been sized to its page.
        273 => Gate::app(|app| {
            crate::popup::extension(app) == Some(EXT_ID) && crate::popup::view(app).is_some() && app.win().overlay.mode == Mode::Hidden
        })
        .and(Script {
            view: crate::popup::view,
            js: || {
                "`n=${document.body && document.body.dataset.n};iw=${innerWidth};ih=${innerHeight}`".to_string()
            },
            ok: |r| {
                let (iw, ih) = (num(r, "iw"), num(r, "ih"));
                field(r, "n").parse::<u32>().is_ok()
                    && iw >= crate::popup::MIN_W
                    && ih >= crate::popup::MIN_H
                    && iw < crate::popup::POPUP_W
                    && ih < 100.0
            },
        })
        .quiet(),
        // The popup's `window.close()` (step 273) closed it, and the focus
        // is back on its button.
        274 => Gate::app(|app| crate::popup::view(app).is_none())
            .and(in_ui(|| "document.activeElement ? document.activeElement.id : ''".to_string(), |r| r == "ext-btn")),
        // The popup's page has its frame, and the frame its link.
        276 => Gate::script(Script {
            view: crate::popup::view,
            js: || EXT_FRAME_JS.to_string(),
            ok: |r| field(r, "frame") == "true" && field(r, "link") == "true" && num(r, "w") > 0.0 && num(r, "h") > 0.0,
        }),
        // The window's move (step 277) closed the popup.
        278 => Gate::app(|app| crate::popup::view(app).is_none()),
        // The question about the removal is drawn, and the Esc and the
        // second click (step 279) are not sent before.
        279 => Gate::app(|app| overlay_shows(app, Mode::Extensions)).and(in_overlay(
            || {
                "(() => { const no = document.querySelector('#x-list [data-ctl=\"no\"]'); return `ask=${!!no};focus=${document.activeElement.dataset.ctl}`; })()"
                    .to_string()
            },
            |r| field(r, "ask") == "true" && field(r, "focus") == "no",
        )),
        // The removal (step 279) is through: the list, the file's folder,
        // the tabs and the page's status all say so.
        280 => Gate::app(|app| {
            !app.extensions.list().iter().any(|l| l.id == EXT_ID)
                && !app.extensions.records().iter().any(|e| e.id == EXT_ID)
                && crate::ext_ui::allowed().is_empty()
                && app.extensions.root().is_none_or(|r| !r.join(EXT_ID).exists())
                && app.win().tabs.len() as i64 == recall("tabs-before-remove") - 1
        })
        .and(in_overlay(
            || "`rows=${document.querySelectorAll('#x-list li').length};status=${document.getElementById('x-status').textContent}`".to_string(),
            |r| field(r, "rows") == "0" && field(r, "status") == "XB Selftest removed.",
        )),
        // WebView2 has added the extension that Taser did not install (the
        // answer is the callback of step 281).
        282 => Gate::app(|_| UNKNOWN_ADDED.load(Ordering::SeqCst)),
        // The reconcile (step 282) has turned it off and kept it unrecorded.
        283 => Gate::app(|app| {
            let l = app.extensions.list().into_iter().find(|l| l.id == EXT_ID);
            l.is_some_and(|l| l.source.is_none() && !l.enabled && l.installed)
                && !app.extensions.records().iter().any(|e| e.id == EXT_ID)
        }),
        // The page lists it with its mark.
        284 => Gate::app(|app| overlay_shows(app, Mode::Extensions)).and(in_overlay(
            || EXT_ROW_JS.to_string(),
            |r| field(r, "rows") == "1" && field(r, "id") == EXT_ID && field(r, "text").contains("Installed outside Taser"),
        )),
        // The switch (step 284) turned it on, unrecorded.
        285 => Gate::app(|app| {
            app.extensions.list().iter().any(|l| l.id == EXT_ID && l.enabled)
                && !app.extensions.records().iter().any(|e| e.id == EXT_ID)
                && crate::ext_ui::allowed() == [EXT_ID]
                && app.win().overlay.mode == Mode::Extensions
        }),
        // Its removal is through, and the page says so.
        286 => Gate::app(|app| {
            !app.extensions.list().iter().any(|l| l.id == EXT_ID)
                && crate::ext_ui::allowed().is_empty()
                && app.win().overlay.mode == Mode::Extensions
        })
        .and(in_overlay(
            || "`rows=${document.querySelectorAll('#x-list li').length};status=${document.getElementById('x-status').textContent}`".to_string(),
            |r| field(r, "rows") == "0" && field(r, "status") == "XB Selftest removed.",
        )),
        // The first-run install was tried again after the busy answer.
        288 => Gate::app(|app| fake::starts() == 2 && app.extensions.first_run.run == Run::AfterBusy),
        289 => Gate::app(|app| {
            fake::starts() == 3
                && app.extensions.first_run_ubol() == State::Done
                && app.extensions.first_run.run == Run::Over
        }),
        290 => Gate::app(|app| ext_done(app) && app.extensions.first_run_ubol() == State::UserRemoved),
        // The page (step 290) has loaded before the extension is added.
        291 => Gate::app(|app| titled(app, "https://example.com/", "Example Domain")),
        // The extension is added again.
        292 => Gate::app(ext_done),
        // The remove question is up, drawn.
        294 => Gate::app(|app| {
            app.win().overlay.mode == Mode::Store
                && app.win().overlay.view().is_some_and(visible)
                && app.webstore.busy_with() == Some(EXT_ID)
        })
        .and(in_overlay(
            || STORE_ASK_JS.to_string(),
            |r| {
                field(r, "hidden") == "false"
                    && field(r, "title") == "Remove this extension?"
                    && field(r, "yes") == "Remove"
                    && field(r, "focus") == "x-no"
            },
        )),
        // "No" (step 294) closed it.
        295 => Gate::app(|app| overlay_closed(app) && app.webstore.busy_with().is_none()),
        // The install from the fake store (step 296) is through.
        297 => Gate::app(|app| {
            let id = update_id();
            app.extensions.records().iter().any(|e| {
                e.id == id && e.version == "1.0" && e.source == crate::extensions::Source::Cws && e.dir.ends_with("1.0")
            }) && app.win().overlay.mode != Mode::Store
                && app.webstore.busy_with().is_none()
        }),
        298 | 300 => Gate::app(ext_done),
        // The page's button (step 300) started the check, and 1.1 is in.
        301 => Gate::app(|app| {
            let id = update_id();
            updated_to(app, "1.1")
                && app.extensions.records().iter().any(|e| e.id == id && e.dir.ends_with("1.1"))
                && store_asked(&update_codebase("1.1"))
        })
        .and(in_overlay(
            || CHECK_PAGE_JS.replace("__ID__", &update_id()),
            |r| {
                field(r, "title") == "Extensions"
                    && field(r, "status") == "1 update found| installing one at a time."
                    && field(r, "button") == "false"
            },
        )),
        // The check of step 301 has been answered, once (and no download).
        302 => Gate::app(|app| store_asked_since() && app.webstore.busy_with().is_none()),
        // The package (step 302) was fetched, and refused.
        303 => Gate::app(|app| store_asked(&update_codebase("1.2")) && app.webstore.busy_with().is_none()),
        304 => Gate::app(|app| store_asked_since() && app.webstore.busy_with().is_none()),
        // The package that wants more (step 304) was fetched, with the
        // menu open.
        305 => Gate::app(|app| store_asked(&update_codebase("1.3")) && app.win().overlay.mode == Mode::Menu),
        306 => Gate::app(overlay_closed),
        // The question about the new permissions is up, drawn.
        307 => Gate::app(question_up).and(in_overlay(
            || STORE_ASK_JS.to_string(),
            |r| {
                field(r, "title") == "Update this extension?"
                    && field(r, "yes") == "Update"
                    && field(r, "meta").contains("Version 1.3")
                    && field(r, "items") == "1"
            },
        )),
        // "No" (step 307) closed it, and 1.1 stays.
        308 => Gate::app(|app| overlay_closed(app) && updated_to(app, "1.1")),
        // The package was fetched again, in the background, and no question.
        309 => Gate::app(|app| {
            crate::webstore::fake::asked().iter().filter(|u| **u == update_codebase("1.3")).count() as i64
                > recall("upd-asked")
                && overlay_closed(app)
                && app.webstore.busy_with().is_none()
        }),
        // The remove question is up (step 309), and the update check it ran
        // alongside has reached the store: it is that check the question
        // holds back, so the step's "not asked" proves something.
        310 => Gate::app(|app| question_up(app) && store_asked_since()),
        // "No" (step 310) closed it, and the update that waited is in.
        311 => Gate::app(|app| {
            let home = app.extensions.root().map(|r| r.join(update_id()));
            overlay_closed(app)
                && updated_to(app, "1.4")
                && home.is_some_and(|h| h.join("1.4").join("manifest.json").is_file() && !h.join("1.1").exists())
        }),
        // The timer's check (step 311) was asked, and has been noted.
        312 => Gate::app(|app| store_asked_since() && app.extensions.last_update_check().is_some_and(|l| l > 0)),
        // The question comes over the page.
        314 | 316 => Gate::app(question_up),
        // "No" (step 314) closed it and the page is back.
        315 => Gate::app(|app| overlay_shows(app, Mode::Extensions) && updated_to(app, "1.4")),
        // The install of step 317 failed, and the page is back with its error.
        318 => Gate::app(|app| {
            overlay_shows(app, Mode::Extensions) && updated_to(app, "1.4") && app.extensions.last_error().is_none()
        })
        .and(in_overlay(
            || {
                "(() => { const row = document.querySelector('#x-list li[data-id=\"__ID__\"] > p.text-danger'); \
                 return `row=${row ? row.textContent : ''};top=${document.getElementById('x-error').hidden}`; })()"
                    .replace("__ID__", &update_id())
            },
            |r| field(r, "row").starts_with("Last error: The extension could not be added (") && field(r, "top") == "true",
        )),
        _ => return None,
    })
}

/// Set when WebView2 has answered the add of the extension that Taser did
/// not install (step 281): step 282 waits for it.
static UNKNOWN_ADDED: AtomicBool = AtomicBool::new(false);

/// The active page has the keyboard (a closed overlay or tab gives it back a
/// moment after the app has acted, and a click made before that closes a
/// question that the click opens).
fn page_has_keyboard() -> Script {
    in_page(|| "document.hasFocus()".to_string(), |r| r == "true")
}

/// The active tab's renderer has crashed, as the policy marks it.
fn crashed_now(app: &App) -> bool {
    app.win().tabs.active().is_some_and(|id| app.policy.is_crashed(id))
}

/// The page of the crash steps is back: not marked, loaded, and a script
/// runs in its new renderer.
fn crash_page_back() -> Gate {
    Gate::app(|app| !crashed_now(app) && idle(app)).and(in_page(
        || "`${location.href}|${document.readyState}`".to_string(),
        |r| r.starts_with("https://example.org/?policy-crash|complete"),
    ))
}

/// Taser's error page is the document, filled in.
fn error_page_shown(r: &str) -> bool {
    field(r, "doc").starts_with("chrome-error:") && field(r, "h1") == "This site can't be reached"
}

/// The gates of the policy suite: security indicators, external launches,
/// crashes, Taser's error page.
fn policy_gate(n: u32) -> Option<Gate> {
    Some(match n {
        214 => Gate::app(|app| loaded(app, "http://www.msftconnecttest.com/")),
        215 => Gate::app(|app| loaded(app, "https://example.com/?policy")),
        // The permission states are read, and the link is on the page.
        216 => Gate::script(in_page(
            || "`${window.__perm}|${!!document.getElementById('m')}`".to_string(),
            |r| !r.starts_with("undefined") && !r.starts_with("pending") && r.ends_with("|true"),
        )),
        // The click (step 216) asked: the question is up, with the request.
        217 => Gate::app(|app| {
            overlay_shows(app, Mode::Launch) && app.policy.launch.pending(std::time::Instant::now()).is_some()
        })
        .and(in_overlay(
            || LAUNCH_JS.to_string(),
            |r| {
                field(r, "hidden") == "false"
                    && field(r, "scheme") == "mailto"
                    && field(r, "uri") == MAIL_URI
                    && num(r, "h") > 0.0
            },
        )),
        // The question is closed (step 217's "open" found nothing to open),
        // and the page has the keyboard again before it is clicked.
        218 => Gate::app(overlay_closed).and(page_has_keyboard()),
        // The question is up again, drawn.
        219 => Gate::app(|app| {
            overlay_shows(app, Mode::Launch) && app.policy.launch.pending(std::time::Instant::now()).is_some()
        })
        .and(in_overlay(|| LAUNCH_JS.to_string(), |r| field(r, "hidden") == "false")),
        220 => Gate::app(|app| overlay_closed(app) && app.policy.launch.pending(std::time::Instant::now()).is_none())
            .and(page_has_keyboard()),
        // The question is up and its "Open" button works: the page's wait is
        // over (the question has been up for `ANSWER_DELAY`).
        221 | 223 => Gate::app(|app| overlay_shows(app, Mode::Launch))
            .and(in_overlay(|| LAUNCH_JS.to_string(), |r| field(r, "open") == "on")),
        // The launcher got the address once, and the question is closed.
        222 => Gate::app(|app| launched().len() == 1 && overlay_closed(app)),
        // The launcher failed: the question says so.
        225 => Gate::app(|app| {
            let now = std::time::Instant::now();
            app.policy.launch.asking(now)
                && app.policy.launch.pending(now).is_none()
                && app.win().overlay.mode == Mode::Launch
        })
        .and(in_overlay(
            || LAUNCH_JS.to_string(),
            |r| field(r, "failed") == "true" && field(r, "open") == "hidden" && field(r, "cancel") == "Close",
        )),
        // The page's own mailto link (no gesture) was seen and dropped.
        227 => Gate::app(|app| i64::from(app.policy.silent_drops) == recall("silent-drops") + 1),
        // The page of the certificate steps has loaded.
        229 => Gate::app(|app| loaded(app, "https://example.com/?policy-cert")),
        230 => Gate::app(|app| loaded(app, "https://example.org/?policy")),
        // The load of the host that cannot load has ended.
        231 => Gate::app(|app| idle(app) && active_url(app).contains("yol")),
        232 => Gate::app(|app| loaded(app, "https://example.org/?policy-crash") && !crashed_now(app)),
        // The crash (steps 232, 235, 238) was reported.
        233 | 236 | 239 => Gate::app(|app| crashed_now(app) && idle(app)),
        // The reload (step 233 or 236) brought the page back.
        234 | 237 => crash_page_back(),
        // No script of the step before is left to be lost with the page.
        235 | 238 => Gate::app(|_| answered()),
        // The failed load has ended, and ended the mark.
        240 => Gate::app(|app| idle(app) && !crashed_now(app) && active_url(app).contains("yol")),
        242 => Gate::app(|app| loaded(app, "https://example.org/?error-page-before")),
        // Taser's error page is the document.
        243 => Gate::app(|app| {
            active_url(app) == ERROR_URL
                && page_url(app) == ERROR_URL
                && idle(app)
                && active_tab(app).is_some_and(|t| t.can_back)
        })
        .and(in_page(|| ERROR_PAGE_JS.to_string(), |r| error_page_shown(r) && field(r, "retry_vis") == "true")),
        244 => Gate::app(|app| active_title(app) == "This site can't be reached"),
        // The retry (step 244) made a new error document, in the same entry.
        245 => Gate::app(idle).and(in_page(
            || ERROR_PAGE_JS.to_string(),
            |r| {
                error_page_shown(r)
                    && field(r, "mark") == "undefined"
                    && num(r, "hl") as i64 == recall("error_page_history")
            },
        )),
        246 => Gate::app(|app| loaded(app, "https://example.org/?error-page-before")),
        247 => Gate::app(|app| active_url(app) == ERROR_URL && idle(app))
            .and(in_page(|| ERROR_PAGE_JS.to_string(), error_page_shown)),
        // The page of step 248 has loaded: its navigation would close the list.
        249 => Gate::app(|app| loaded(app, "https://example.org/?frag")),
        250 => Gate::app(|app| overlay_shows(app, Mode::History)),
        // The page's jump (step 250) has reached the address.
        251 => Gate::app(|app| active_url(app).ends_with("#x")),
        252 => Gate::app(overlay_closed),
        253 => Gate::app(|app| overlay_shows(app, Mode::Bookmarks))
            .and(in_overlay(|| BM_EDITOR_JS.to_string(), |r| field(r, "shown") == "true")),
        254 => Gate::app(|app| overlay_closed(app) && app.bookmarks.contains(&page_url(app))),
        256 => Gate::app(|app| overlay_shows(app, Mode::Launch)),
        // The menu is up, with the keyboard.
        257 => Gate::app(|app| overlay_shows(app, Mode::Menu)).and(in_overlay(
            || "`focus=${document.hasFocus()};item=${document.activeElement.dataset.item || 'none'}`".to_string(),
            |r| field(r, "focus") == "true" && field(r, "item") != "none",
        )),
        _ => return None,
    })
}

/// The address `settings.json` was written to, as text.
fn settings_file() -> String {
    crate::store::data_dir()
        .map(|d| d.join("settings.json"))
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default()
}

/// What the site information panel (or its tab-menu cousin) shows.
fn site_panel(r: &str) -> bool {
    field(r, "hidden") == "false" && field(r, "host") == "127.0.0.1" && field(r, "focus") == "INPUT"
}

/// The tab menu of tab `key` is up and drawn.
fn tab_menu_up(app: &App, key: &'static str) -> bool {
    overlay_shows(app, Mode::TabMenu) && app.win().overlay.menu_tab == Some(recall(key) as TabId)
}

/// The gates of the settings suite: the new tab page, the home address,
/// privacy, site information, pinned tabs, bookmark transfer, clearing at
/// quit, appearance and Taser's own update.
fn settings_gate(n: u32) -> Option<Gate> {
    Some(match n {
        319 => Gate::app(overlay_closed),
        // The blank tab is up, its page drawn, and its own background given up.
        320 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("nt-tabs") + 1
                && active_url(app) == crate::url::BLANK
                && app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| !t.blank_tint)
        })
        .and(in_page(
            || NEWTAB_JS.to_string(),
            |r| {
                field(r, "main") == "true"
                    && field(r, "ph") == crate::i18n::t("newtab.search")
                    && field(r, "bad") == "0"
            },
        )),
        // The search box's address has loaded (it would close the page that
        // step 321 opens).
        321 => Gate::app(|app| loaded(app, "https://example.com")),
        322 => Gate::app(|app| app.settings.home_url() == "https://example.org").and(in_settings(
            || HOME_STATUS_JS.to_string(),
            |r| field(r, "s") == "Home page changed." && field(r, "v") == "https://example.org",
        )),
        323 => Gate::script(in_settings(
            || HOME_STATUS_JS.to_string(),
            |r| {
                field(r, "s") == "Enter a web address, for example example.com."
                    && field(r, "v") == "javascript:alert(1)"
            },
        )),
        324 => Gate::app(|app| loaded(app, "https://example.org")),
        325 => Gate::app(|app| app.settings.home_url() == crate::url::BLANK),
        // The home button opened the new tab page, and it lists the sites.
        326 => Gate::app(|app| active_url(app) == crate::url::BLANK && idle(app)).and(in_page(
            || NEWTAB_JS.to_string(),
            |r| field(r, "main") == "true" && field(r, "ex") == "true" && field(r, "bad") == "0",
        )),
        // The page, and the image it loads, were asked for, and it is loaded.
        328 => Gate::app(|app| {
            let hits = privacy_hits();
            idle(app) && hits.iter().any(|(p, _)| p == "/gpc?a=1") && hits.iter().any(|(p, _)| p == "/gpc-img")
        }),
        329 => Gate::app(|app| loaded(app, &format!("http://127.0.0.1:{}/gpc?b=2", recall("privacy-port")))),
        // The page of the https attempt is Taser's error page.
        330 => Gate::app(|app| active_url(app) == HTTPS_ONLY_HTTP.replacen("http:", "https:", 1) && idle(app)).and(
            in_page(
                || HTTPS_ONLY_JS.to_string(),
                |r| {
                    field(r, "doc").starts_with("chrome-error:")
                        && field(r, "h1") == crate::error_page::https_only_texts().0
                        && field(r, "url") == HTTPS_ONLY_HTTP
                        && field(r, "open") == crate::i18n::t("error.open-http")
                },
            ),
        ),
        331 => Gate::app(|app| loaded(app, HTTPS_ONLY_HTTP) && active_url(app) == HTTPS_ONLY_HTTP),
        332 => Gate::app(|app| loaded(app, "http://www.msftconnecttest.com/connecttest.txt?again")),
        // The page is up with the three privacy switches on.
        334 => Gate::app(settings_shows).and(in_settings(
            || {
                "['s-https', 's-strip', 's-gpc'].map((id) => `${id}=${document.getElementById(id)?.checked}`).join(';')"
                    .to_string()
            },
            |r| ["s-https", "s-strip", "s-gpc"].iter().all(|k| field(r, k) == "true"),
        )),
        335 => Gate::app(|app| {
            let s = &app.settings.value;
            !s.https_only && !s.strip_params && !s.gpc
        }),
        // The server was asked for the address as typed, and it has loaded.
        336 => Gate::app(|app| idle(app) && privacy_hits().iter().any(|(p, _)| p.starts_with("/gpc?utm_source=x"))),
        // The panel is up for the page's origin, drawn, and the button says so.
        338 => Gate::app(|app| {
            overlay_shows(app, Mode::SiteInfo)
                && app.win().site.origin() == format!("http://127.0.0.1:{}", recall("privacy-port"))
        })
        .and(in_overlay(
            || SITE_JS.to_string(),
            |r| site_panel(r) && field(r, "names") == "Location,Camera,Microphone,Notifications,Clipboard,Autoplay",
        )),
        // The panel says the permission is saved.
        339 => Gate::script(in_overlay(
            || SITE_JS.to_string(),
            |r| field(r, "geo") == "2" && field(r, "status") == crate::i18n::t(crate::site_info::SAID_SAVED),
        )),
        // The site's data was deleted, and the panel says so.
        341 => Gate::app(|app| app.win().site.cleared == Some(true)).and(in_overlay(
            || SITE_JS.to_string(),
            |r| field(r, "status") == crate::i18n::t(crate::site_info::SAID_CLEARED),
        )),
        // The page has loaded again.
        342 => Gate::app(idle),
        // The tab menu of tab `a` is up, drawn.
        345 => Gate::app(|app| tab_menu_up(app, "pin-a")).and(in_overlay(
            || TAB_MENU_JS.to_string(),
            |r| {
                field(r, "shown") == "true"
                    && field(r, "pin") == "Pin tab"
                    && field(r, "close") == "true"
                    && field(r, "focus") == "true"
            },
        )),
        // Both are pinned, the menu is closed and the tab has the focus.
        346 => Gate::app(|app| {
            let (a, b) = (recall("pin-a") as TabId, recall("pin-b") as TabId);
            tab_order(app) == [b, a] && is_pinned(app, a) && is_pinned(app, b) && overlay_closed(app)
        })
        .and(in_ui(|| "String(document.activeElement.dataset.id)".to_string(), |r| r == recall("pin-a").to_string())),
        // The menu of the pinned tab offers "Unpin tab" only.
        347 => Gate::app(|app| tab_menu_up(app, "pin-b")).and(in_overlay(
            || TAB_MENU_JS.to_string(),
            |r| field(r, "pin") == "Unpin tab" && field(r, "close") == "false" && field(r, "focus") == "true",
        )),
        // Esc closed it, and the tab has the focus back.
        348 => Gate::app(|app| overlay_closed(app) && app.win().overlay.menu_tab.is_none()).and(in_ui(
            || "String(document.activeElement.dataset.id)".to_string(),
            |r| r == recall("pin-b").to_string(),
        )),
        349 => Gate::app(|app| {
            let (a, b) = (recall("pin-a") as TabId, recall("pin-b") as TabId);
            tab_order(app) == [b, a] && !is_pinned(app, a) && is_pinned(app, b) && overlay_closed(app)
        }),
        // The import ran: the bookmarks are in, and the list says so.
        351 => Gate::app(|app| {
            let b = &app.bookmarks;
            b.contains(BM_IMP_A)
                && b.contains(BM_IMP_B)
                && !b.transferring()
                && b.test_pick.is_none()
                && app.win().overlay.mode == Mode::Bookmarks
        })
        .and(in_overlay(bm_note_js_owned, |r| {
            field(r, "list") == "true" && field(r, "note") == "2 bookmarks added, 5 skipped."
        })),
        // The export ran: the file is there, and the list says so.
        352 => Gate::app(|app| {
            !app.bookmarks.transferring()
                && std::fs::read_to_string(dir().join("bm-export.html")).is_ok_and(|t| !t.is_empty())
        })
        .and(in_overlay(bm_note_js_owned, |r| field(r, "list") == "true" && field(r, "note").ends_with(" exported."))),
        // The read of the export's note (step 352) has answered: a script in
        // a hidden webview can answer after the final count.
        353 => Gate::app(|_| answered()),
        // The settings page is up, with the switch off.
        355 => Gate::app(settings_shows).and(in_settings(
            || EXIT_CLEAR_JS.to_string(),
            |r| field(r, "on") == "false" && field(r, "kinds") == "false",
        )),
        // The switch (step 355) is on, with every kind, and the page says so.
        356 => Gate::app(|app| {
            let s = &app.settings.value;
            s.exit_clear && s.exit_clear_history && s.exit_clear_cookies && s.exit_clear_cache
        })
        .and(in_settings(|| EXIT_CLEAR_JS.to_string(), |r| r == "on=true;kinds=true;h=true;k=true;c=true")),
        357 => Gate::app(|app| !app.settings.value.exit_clear_cache),
        358 => Gate::app(|app| app.settings.value.exit_clear_cache),
        // The page has loaded again (step 358 reloaded it).
        359 | 362 => Gate::app(idle),
        // The reads of the steps before are answered: step 361 navigates
        // away from the page they run in.
        360 | 361 => Gate::app(|_| answered()),
        // The page of the appearance steps shows the choice made.
        363 => Gate::app(settings_shows).and(in_settings(|| APPEARANCE_JS.to_string(), |r| r == "system")),
        // Dark: saved, in both profiles, on the window, and in the page.
        364 => Gate::app(|app| {
            app.settings.value.appearance == crate::settings::Appearance::Dark
                && settings_file().contains(r#""appearance":"dark""#)
                && schemes(app) == (Some(2), Some(2))
                && app.win().window.theme() == tao::window::Theme::Dark
        })
        .and(in_web(|| PREFERS_DARK_JS.to_string(), |r| r == "true")),
        365 => {
            Gate::app(|app| schemes(app) == (Some(1), Some(1)) && app.win().window.theme() == tao::window::Theme::Light)
                .and(in_web(|| PREFERS_DARK_JS.to_string(), |r| r == "false"))
        }
        366 => Gate::app(|app| {
            app.settings.value.appearance == crate::settings::Appearance::System && schemes(app) == (Some(0), Some(0))
        }),
        // The menu is up, with the update row.
        368 => Gate::app(|app| overlay_shows(app, Mode::Menu)).and(in_overlay(
            || MENU_UPDATE_ITEM_JS.to_string(),
            |r| field(r, "hidden") == "false" && field(r, "text") == "Update to Taser 99.0.0",
        )),
        // The update page is up, with the release.
        369 => Gate::app(|app| overlay_shows(app, Mode::Update)).and(in_overlay(
            || UPDATE_PAGE_JS.to_string(),
            |r| field(r, "title") == "Taser 99.0.0 is available" && field(r, "state") == "idle",
        )),
        // The (stand-in) download failed, and the page says so.
        370 => Gate::app(|app| app.win().overlay.mode == Mode::Update).and(in_overlay(
            || UPDATE_PAGE_JS.to_string(),
            |r| field(r, "state") == "failed" && field(r, "error") == "The download failed. Try again later.",
        )),
        371 => Gate::app(overlay_closed),
        // The update page is up again, for "Update".
        374 => Gate::app(|app| overlay_shows(app, Mode::Update)),
        // The update that was told to stop has ended.
        375 => Gate::app(|app| crate::update::page::view_state(app) == ("failed", "cancelled")),
        _ => return None,
    })
}

/// `bm_note_js` as a script for a gate.
fn bm_note_js_owned() -> String {
    bm_note_js().to_string()
}

// ---- Turkish (suite `language`) ----

/// The language id `GetUserDefaultUILanguage` gives for Turkish (Turkey).
const WINDOWS_TURKISH: u16 = 0x041F;
/// ... and for English (United States), what a self-test build says Windows is.
const WINDOWS_ENGLISH: u16 = 0x0409;

/// The text of a page that a person would read: each element's own text, and
/// its titles, labels and placeholders, joined by U+0001 into `texts`.
const PAGE_TEXTS_JS: &str = "const texts = [...document.querySelectorAll('body *')].flatMap((e) => \
    [...e.childNodes].filter((n) => n.nodeType === 3).map((n) => n.textContent.trim()) \
    .concat(['title', 'aria-label', 'placeholder'].map((a) => e.getAttribute(a) || ''))).filter(Boolean).join('\\u0001');";

/// The settings page: `title`, `shown` (drawn: it has a section), the language
/// `checked`, the page's `lang`, the `status` line, what has the `focus`, and
/// last the `texts`.
fn language_settings_js() -> String {
    format!(
        "(() => {{ const q = (s) => document.querySelector(s); {PAGE_TEXTS_JS} \
         const c = q('input[name=s-language]:checked'); const f = document.activeElement; \
         return `title=${{q('h1').textContent}};shown=${{!!q('[data-nav][aria-current=true]')}};\
checked=${{c ? c.value : 'none'}};lang=${{document.documentElement.lang}};status=${{q('#s-status').textContent}};\
focus=${{f && f.name ? f.name + '/' + f.value : 'none'}};texts=${{texts}}`; }})()"
    )
}

/// The strip: the page's `lang`, the new tab button's `tip`, the address
/// box's `ph` (placeholder), the menu button's `menu` name, and the `texts`.
fn language_strip_js() -> String {
    format!(
        "(() => {{ const g = (id) => document.getElementById(id); {PAGE_TEXTS_JS} \
         return `lang=${{document.documentElement.lang}};tip=${{g('new-tab').title}};ph=${{g('address').placeholder}};\
menu=${{g('menu-btn').getAttribute('aria-label')}};texts=${{texts}}`; }})()"
    )
}

/// The main menu: the zoom button's text (`zoom`) and name (`zlabel`), the
/// pin row (`pin`), and the first text of the Settings and History rows.
fn language_menu_js() -> String {
    "(() => { const g = (id) => document.getElementById(id); \
     const it = (n) => { const b = document.querySelector(`#menu [data-item=${n}]`); return b && b.firstChild ? b.firstChild.textContent : ''; }; \
     return `zoom=${g('m-zoom').textContent};zlabel=${g('m-zoom').getAttribute('aria-label')};pin=${g('m-pin').textContent};\
settings=${it('settings')};history=${it('history')}`; })()"
        .to_string()
}

/// A new tab page: its `lang`, the search box's `ph` and `label`, and the
/// headings of its lists, joined by `|`.
fn language_newtab_js() -> String {
    "(() => { const q = document.getElementById('xb-q'); \
     return `lang=${document.documentElement.lang};ph=${q ? q.placeholder : ''};label=${q ? q.getAttribute('aria-label') : ''};\
h2=${[...document.querySelectorAll('#xb-newtab h2')].map((h) => h.textContent).join('|')}`; })()"
        .to_string()
}

/// The error page's text, one line of its text each, joined by U+0001.
const ERROR_TEXTS_JS: &str = "document.body.innerText.split('\\n').join('\\u0001')";

/// The texts of `r` (a result ending in `;texts=...`, or just the texts).
fn texts_of(r: &str) -> Vec<&str> {
    let texts = r.split_once(";texts=").map_or(r, |(_, t)| t);
    texts.split('\u{1}').collect()
}

/// The keys under `prefixes` that a page still says in `from`, where `to` has
/// them different: none, if the page is in `to`. A text with `{places}` is
/// left out (it is never on a page as the table has it). A text counts as left
/// when it is a whole text of the page (an element's own text, or a title, label
/// or placeholder): a missed key shows as exactly that, and a part of a longer
/// text may be a path or a name that is not a key.
fn left_over(texts: &[&str], prefixes: &[&str], from: crate::i18n::Language, to: crate::i18n::Language) -> Vec<String> {
    use crate::i18n::{keys, text_in};
    let mut left: Vec<String> = keys()
        .filter(|k| prefixes.iter().any(|p| k.starts_with(p)))
        .filter(|k| {
            let (Some(old), Some(new)) = (text_in(from, k), text_in(to, k)) else { return false };
            old != new && !old.contains('{') && texts.contains(&old)
        })
        .map(str::to_string)
        .collect();
    left.sort();
    left
}

/// The keys the overlay's page holds text for (all its pages are in the one
/// document, hidden or not), and the strip's.
const OVERLAY_KEYS: &[&str] = &[
    "settings.",
    "menu.",
    "history.",
    "bookmarks.",
    "extensions.",
    "ask.",
    "site.",
    "launch.",
    "update.",
    "browsing-data.",
    "common.",
];
const STRIP_KEYS: &[&str] = &["strip.", "security.", "suggest.", "common."];

/// The settings tab as Rust has it, for a check on what its page shows.
fn settings_state(app: &App) -> String {
    let w = app.win();
    format!(
        "active={:?};settings={:?};visible={}",
        w.tabs.active(),
        w.tabs.settings_tab(),
        settings_view(app).is_some_and(visible)
    )
}

/// The app is in `lang`, the strip has said `ready` again after the language
/// changed, and the settings tab is the shown one (its page is loaded again).
fn language_loaded(app: &App, lang: crate::i18n::Language) -> bool {
    crate::i18n::current() == lang && app.win().ui_ready && settings_shows(app)
}

/// The gates of the language suite.
fn language_gate(n: u32) -> Option<Gate> {
    use crate::i18n::Language;
    // The scripts of the step before are answered: this step ends the view
    // they run in (a language change drops the overlay and reloads the strip,
    // a close hides the overlay, a navigation ends the page).
    let after_answers = Gate::app(|_| answered());
    Some(match n {
        // The tab search's (step 399's) scripts are answered: this step
        // closes the list and the tabs they ran in.
        400 | 403 | 405 | 407 | 409 | 412 | 414 => after_answers,
        // The settings page is up.
        402 => Gate::app(settings_shows).and(in_settings(language_settings_js, |r| field(r, "shown") == "true")),
        // Turkish is in use, the strip has loaded again, and the settings page
        // is back on a new overlay, drawn in Turkish.
        404 => Gate::app(|app| language_loaded(app, Language::Turkish)).and(in_settings(language_settings_js, |r| {
            field(r, "shown") == "true" && field(r, "title") == "Ayarlar" && field(r, "checked") == "tr"
        })),
        // The menu is up, drawn for the page (its zoom button is set then).
        406 => Gate::app(|app| overlay_shows(app, Mode::Menu))
            .and(in_overlay(language_menu_js, |r| field(r, "zoom") == "%100")),
        // The error page is the tab's document, in Turkish, and the tab has its title.
        408 => {
            Gate::app(|app| active_url(app) == ERROR_URL && idle(app) && active_title(app) == "Bu siteye ulaşılamıyor")
                .and(in_page(
                    || ERROR_PAGE_JS.to_string(),
                    |r| error_page_in(r, "Bu siteye ulaşılamıyor") && field(r, "retry_vis") == "true",
                ))
        }
        // The new tab is up, and its page drawn in Turkish.
        410 => Gate::app(|app| app.win().tabs.len() == 2 && active_url(app) == crate::url::BLANK && idle(app))
            .and(in_page(language_newtab_js, |r| field(r, "ph") == "Arayın veya adres girin")),
        411 => Gate::app(settings_shows)
            .and(in_settings(language_settings_js, |r| field(r, "shown") == "true" && field(r, "checked") == "tr")),
        413 | 416 => Gate::app(|app| language_loaded(app, Language::English))
            .and(in_settings(language_settings_js, |r| {
                field(r, "shown") == "true" && field(r, "title") == "Settings" && field(r, "checked") == "en"
            })),
        415 => Gate::app(|app| language_loaded(app, Language::Turkish)).and(in_settings(language_settings_js, |r| {
            field(r, "shown") == "true" && field(r, "title") == "Ayarlar" && field(r, "checked") == "system"
        })),
        _ => return None,
    })
}

// ---- Pause, resume and cancel of a download (suite `downloads`) ----

/// The strip's downloads button is shown and marked busy (`xb.downloads`).
const DOWNLOADS_BUSY_JS: &str = "(() => { const b = document.getElementById('downloads-btn'); \
    return String(!b.hidden && b.hasAttribute('data-busy')); })()";

/// The strip's downloads button is shown and not marked busy.
const DOWNLOADS_IDLE_JS: &str = "(() => { const b = document.getElementById('downloads-btn'); \
    return String(!b.hidden && !b.hasAttribute('data-busy')); })()";

/// What the counts have changed by since step 417 took them: the downloads
/// started, running now, completed and failed.
fn downloads_since(app: &App) -> (i64, i64, i64, i64) {
    let d = &app.downloads;
    (
        i64::from(d.started) - recall("dl-started"),
        i64::from(d.active),
        i64::from(d.completed) - recall("dl-completed"),
        i64::from(d.failed) - recall("dl-failed"),
    )
}

/// WebView2 has received bytes of the download, more than `than`.
fn download_has_more_than(than: i64) -> bool {
    crate::native::download_progress().is_some_and(|(got, _)| got > than)
}

/// The gates of the downloads suite.
fn download_gate(n: u32) -> Option<Gate> {
    let busy = in_ui(|| DOWNLOADS_BUSY_JS.to_string(), |r| r == "true");
    let idle = in_ui(|| DOWNLOADS_IDLE_JS.to_string(), |r| r == "true");
    Some(match n {
        // The scripts of the step before are answered: this step navigates
        // the tab they may run in.
        417 => Gate::app(|_| answered()),
        // The download began, some of it is in, and the strip shows it busy.
        418 => Gate::app(|app| downloads_since(app).0 == 1 && download_has_more_than(0)).and(busy),
        // The pause was heard: nothing runs, and the strip shows it.
        419 => Gate::app(|app| downloads_since(app).0 == 1 && downloads_since(app).1 == 0).and(idle),
        // It runs again and more bytes came in than when it was paused.
        420 => {
            Gate::app(|app| downloads_since(app).1 == 1 && download_has_more_than(recall("dl-paused-bytes"))).and(busy)
        }
        // The cancel was heard: it ended, and the strip shows nothing busy.
        421 => Gate::app(|app| downloads_since(app).1 == 0 && downloads_since(app).3 == 1).and(idle),
        _ => return None,
    })
}

/// `r` (`ERROR_PAGE_JS`) is Taser's error page with `title` as its heading.
fn error_page_in(r: &str, title: &str) -> bool {
    field(r, "doc").starts_with("chrome-error:") && field(r, "h1") == title
}

/// The gate of step `n`: the event the step's first check expects.
fn gate(n: u32) -> Option<Gate> {
    Some(match n {
        // What `enter` did has happened.
        SETTLED => Gate::app(entered),
        // The resize to 820 px (step 43) has reached the strip.
        44 => {
            Gate::script(Script { view: |app| Some(&app.win().ui), js: tab_strip_js, ok: |r| strip_settled(r, 820.0) })
        }
        // The click on a tab (step 44) was heard, and the resize to the
        // narrowest window has reached the strip.
        45 => Gate {
            app: Some(|app| app.win().tabs.active() == Some(recall("click") as TabId)),
            script: Some(Script { view: |app| Some(&app.win().ui), js: tab_strip_js, ok: |r| strip_settled(r, MIN_W) }),
            quiet: false,
        },
        // The fetch step 6 started has settled (it is blocked, if the test
        // hosts hold): `live-host-is-unreachable` reads its answer. And the
        // page's own address and title changes (`pushState`) have arrived.
        7 => Gate::app(|app| active_url(app) == "https://example.org/pushed" && active_title(app) == "Pushed")
            .and(in_page(|| "String(window.__live)".to_string(), |r| r == "blocked" || r == "reached")),
        // The local page of step 212 has loaded.
        213 => Gate::app(|app| active_url(app).starts_with("http://127.0.0.1:") && active_title(app) == "Plain"),
        // The start-up reconcile is over and WebView2 has answered its
        // re-adds: step 258 reads what it left (a suite that starts here is
        // asked for ~3.5 s after the start, and the reconcile may not be done).
        258 => Gate::app(|app| app.extensions.settled()),
        // The eight pages of the tab search (step 377) are loaded and titled.
        378 => Gate::app(tab_search_ready),
        // The list for a typed address is drawn: its first row is that tab's.
        380 => suggest_list_gate(|r| suggest_rows(r).first() == Some(&(true, TS_ALPHA))),
        // The ↓ (step 380) was heard: the address box holds the chosen row.
        381 => Gate::script(Script {
            view: |app| Some(&app.win().ui),
            js: || "document.getElementById('address').value".to_string(),
            ok: |r| r == TS_ALPHA,
        }),
        // Enter (step 381) has switched to that tab.
        382 => Gate::app(|app| app.win().tabs.active().is_some() && app.win().tabs.active() == tab_on(app, TS_ALPHA)),
        // The list for a word of a title is drawn: it has tab rows.
        384 | 398 => suggest_list_gate(|r| suggest_rows(r).iter().any(|(tab, _)| *tab)),
        // The list for the address of a tab that is not the current one.
        385 => suggest_list_gate(|r| suggest_rows(r).first() == Some(&(true, TS_ZULU))),
        // The click (step 385) switched to that tab.
        386 => Gate::app(|app| app.win().tabs.active().is_some() && app.win().tabs.active() == tab_on(app, TS_ZULU)),
        // The list for the current tab's address: its history row only.
        388 => suggest_list_gate(|r| suggest_rows(r).first() == Some(&(false, TS_ZULU))),
        // The list for the page two tabs are on.
        389 => suggest_list_gate(|r| suggest_rows(r).first() == Some(&(true, TS_BRAVO))),
        // Enter (step 389) has switched to the first of those tabs.
        390 => Gate::app(|app| app.win().tabs.active().is_some() && app.win().tabs.active() == tab_on(app, TS_BRAVO)),
        // The list for the address of the closed tab: its history row only.
        392 => suggest_list_gate(|r| suggest_rows(r).first() == Some(&(false, TS_DELTA))),
        // The list for the tab that step 393 closes under it.
        393 => suggest_list_gate(|r| suggest_rows(r).first() == Some(&(true, TS_ECHO))),
        // The pick of the closed tab's row (step 394) loaded its address.
        395 => Gate::app(|app| same_page(&active_url(app), TS_ECHO)),
        // The list for the address of the tab with `user:pw@` in it.
        396 => suggest_list_gate(|r| suggest_rows(r).first() == Some(&(true, "https://httpbin.org/?tabsrch=cred"))),
        // The list for the user name and password has no tab row (it closed,
        // or was drawn again without one); likewise for the short query.
        397 | 399 => suggest_list_gate(|r| !suggest_rows(r).iter().any(|(tab, _)| *tab)),
        _ => {
            return page_gate(n)
                .or_else(|| overlay_gate(n))
                .or_else(|| policy_gate(n))
                .or_else(|| settings_gate(n))
                .or_else(|| language_gate(n))
                .or_else(|| download_gate(n))
                .or_else(|| windows_gate(n))
                .or_else(|| download_list_gate(n))
                .or_else(|| private_gate(n))
                .or_else(|| newtab_gate(n))
                .or_else(|| popups_gate(n))
                .or_else(|| tab_hit_gate(n))
                .or_else(|| address_bar_gate(n))
                .or_else(|| settings_tab_gate(n))
                .or_else(|| tab_sleep_gate(n))
                .or_else(|| close_zoom_save_gate(n))
                .or_else(|| pip_gate(n))
                .or_else(|| reader_gate(n))
                .or_else(|| signin_sites_gate(n))
                .or_else(|| tab_groups_gate(n))
                .or_else(|| recently_closed_gate(n))
                .or_else(|| extension_gate(n));
        }
    })
}

/// Whether step `n`'s gate is open now. If not, tells the clock thread
/// (`ANSWER`), now, or when the gate's script answers.
fn gate_open(app: &App, n: u32) -> bool {
    if OPEN.load(Ordering::SeqCst) == n + 1 {
        return true;
    }
    let Some(gate) = gate(n) else { return true };
    if gate.app.is_some_and(|holds| !holds(app)) {
        ANSWER.store(NOT_READY, Ordering::SeqCst);
        return false;
    }
    let Some(script) = gate.script else { return true };
    let ask = ASK.load(Ordering::SeqCst);
    let answer = move |open: bool| {
        if ASK.load(Ordering::SeqCst) == ask {
            ANSWER.store(if open { READY } else { NOT_READY }, Ordering::SeqCst);
        }
    };
    let started = (script.view)(app).map(|v| {
        if gate.quiet {
            crate::native::run_without_gesture(v, &(script.js)(), move |value| {
                answer(value.as_ref().and_then(|v| v.as_str()).is_some_and(script.ok));
            });
            return Ok(());
        }
        // Every real result is JSON; wry passes "" when the script threw
        // (the view is not ready yet).
        v.evaluate_script_with_callback(&(script.js)(), move |r| answer(!r.is_empty() && (script.ok)(&decode(&r))))
    });
    if !matches!(started, Some(Ok(()))) {
        ANSWER.store(NOT_READY, Ordering::SeqCst);
    }
    false
}

/// The step (plus one) that ran last: one asked for twice runs once.
static LAST_RUN: AtomicU32 = AtomicU32::new(0);
/// How many `ENTER`s, and `SETTLED`s after them, have run: the same guard for
/// the items that are not steps. A re-send after `ANSWER_MAX` leaves two
/// copies in the event queue, and the second must not enter the suite again
/// in the middle of its steps.
static ENTERED: AtomicU32 = AtomicU32::new(0);
static SETTLED_RUNS: AtomicU32 = AtomicU32::new(0);
static FINISHED: AtomicBool = AtomicBool::new(false);
/// Whether the `enter` that ran last built the overlay (`entered` waits for
/// its page only then).
static ENTERED_OVERLAY: AtomicBool = AtomicBool::new(false);

/// The `k`th (counting from 0) `ENTER` of `items`: the `LAST_RUN` it is due
/// at (the step before it, plus one; 0 at the start of the run) and the suite
/// it enters. A copy of `ENTER` that is not due (an earlier one ran twice) is
/// asked for when `LAST_RUN` is something else, or there is no such `ENTER`.
fn enter_at(items: &[(u32, u64)], k: usize) -> Option<(u32, &'static Suite)> {
    let at = items.iter().enumerate().filter(|(_, (n, _))| *n == ENTER).map(|(i, _)| i).nth(k)?;
    let before = items[..at].iter().rev().map(|(n, _)| *n).find(|n| *n < ENTER).map_or(0, |n| n + 1);
    let first = items[at..].iter().map(|(n, _)| *n).find(|n| *n < ENTER)?;
    Some((before, SUITES.iter().find(|s| s.first == first)?))
}

pub fn step(app: &mut App, n: u32) {
    if n >= shots::FIRST {
        return shots::step(app, n);
    }
    if n >= ENTER {
        // Not steps: no place among their numbers.
        if n == ENTER {
            let k = ENTERED.load(Ordering::SeqCst);
            if let Some((due, suite)) = enter_at(&plan().items, k as usize)
                && LAST_RUN.load(Ordering::SeqCst) == due
            {
                ENTERED.store(k + 1, Ordering::SeqCst);
                ENTERED_OVERLAY.store(suite.needs_overlay, Ordering::SeqCst);
                enter(app, suite);
            }
        } else if n == FINISH {
            if !FINISHED.swap(true, Ordering::SeqCst) {
                finish_run();
                app.quit = true;
            }
        } else if !gate_open(app, n) {
            return;
        } else if SETTLED_RUNS.load(Ordering::SeqCst) < ENTERED.load(Ordering::SeqCst) {
            SETTLED_RUNS.fetch_add(1, Ordering::SeqCst);
            settled(app);
        }
        return ANSWER.store(RAN, Ordering::SeqCst);
    }
    if LAST_RUN.load(Ordering::SeqCst) > n {
        return ANSWER.store(RAN, Ordering::SeqCst);
    }
    if gate_open(app, n) {
        LAST_RUN.store(n + 1, Ordering::SeqCst);
        if gate(n).is_some() {
            // What changed since the last pass of the loop reaches the strip
            // before the step reads it (the loop does this after every pass).
            app.flush();
        }
        if let Some(suite) = SUITES.iter().find(|s| s.first == n) {
            log(&format!(
                "INFO suite {} begins at step {n} ({} PASS so far)",
                suite.name,
                PASSES.load(Ordering::Relaxed)
            ));
        }
        run(app, n);
        ANSWER.store(RAN, Ordering::SeqCst);
    }
}

/// The state a suite starts from when it does not follow the one before it
/// in the run: one tab with a web page (example.net) loaded, a window of
/// 1200x800 that is neither minimized nor maximized, no overlay open, launches
/// going to the recorder, nothing else asked or pretended. A suite that
/// `needs_overlay` also has the overlay built and its page loaded (the steps
/// send it scripts at once; before its first page loads they are lost).
///
/// A full run is in this state where each suite starts, with these
/// differences: `policy` starts with a second tab (its first step closes it),
/// a suite entered with the overlay has it built before its steps (the full
/// run builds it at step 147 at the earliest), and an overlay built by an
/// earlier suite of the same run stays built for a suite that does not need
/// one. The first part is here, the rest waits in `settled`.
fn enter(app: &mut App, suite: &Suite) {
    log(&format!(
        "INFO entering suite {}: one tab, 1200x800{}",
        suite.name,
        if suite.needs_overlay { ", the overlay built" } else { "" }
    ));
    crate::overlay::close(app);
    app.foreground = None;
    crate::update::page::override_elevated(None);
    LAUNCHED.lock().unwrap().clear();
    app.policy.launch.set_launcher(record_launch);
    close_extra_tabs(app);
    app.win().window.set_minimized(false);
    app.win().window.set_maximized(false);
    app.win().window.set_inner_size(LogicalSize::new(1200.0, 800.0));
    app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.net/".into())));
    if suite.needs_overlay {
        // Builds the overlay and loads its page.
        crate::menu::toggle(app);
    }
}

/// What `enter` waited for is there: closes the overlay (it stays built).
fn settled(app: &mut App) {
    crate::overlay::close(app);
    app.focus_after_switch();
}

/// `enter`'s state: the page is loaded, the window has its size, and the
/// overlay's page is, if `enter` built the overlay.
fn entered(app: &App) -> bool {
    let (w, h) = logical_size(app);
    let loading = app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_none_or(|t| t.loading);
    active_url(app).starts_with("https://example.net/")
        && !loading
        && (w - 1200.0).abs() <= 1.0
        && (h - 800.0).abs() <= 1.0
        && (!ENTERED_OVERLAY.load(Ordering::SeqCst) || app.win().overlay.is_ready())
}

/// The end of every run: what the test hosts answered, their keys removed,
/// the count of PASS lines against what the suites run add up to, and the
/// line the workflow reads.
fn finish_run() {
    log_test_host_requests();
    crate::testhosts::finish();
    if let Err(e) = crate::autostart::delete_test_keys(&crate::autostart::Keys::current()) {
        log(&format!("INFO the test's registry keys were not removed: {e}"));
    }
    let (passes, expected) = (PASSES.load(Ordering::Relaxed), plan().expected);
    if passes != expected {
        check(
            "all-expected-checks-ran",
            false,
            format!("{passes} PASS, want {expected} (a check failed, never ran, or was added)"),
        );
    }
    log(&format!("DONE failures={} checks={passes}", FAILS.load(Ordering::Relaxed)));
}

fn run(app: &mut App, n: u32) {
    match n {
        0 => {
            log(&format!("state {}", app.win().tabs.to_json()));
            // Where the test hosts are (`testhosts`): every step that opens
            // example.com and the like is served by this process.
            log(&format!("INFO test hosts: {:?}", crate::testhosts::browser_args()));
            check("ui-ready", app.win().ui_ready, "UI never sent 'ready'");
            check("one-tab-at-start", app.win().tabs.len() == 1, app.win().tabs.len());
            check("first-tab-visible", only_active_visible(app), "visibility mismatch");
            capture(app, "00-start");
        }
        1 => {
            // Real UI button -> IPC -> Rust.
            ui_js(app, "document.getElementById('new-tab').click()");
        }
        2 => {
            check("ui-plus-button-opens-tab", app.win().tabs.len() == 2, app.win().tabs.len());
            check("new-tab-is-active-and-visible", only_active_visible(app), "visibility mismatch");
            type_in_address(app, "example.com");
        }
        3 => {
            log(&format!("state {}", app.win().tabs.to_json()));
            check("schemeless-gets-https", active_url(app).starts_with("https://example.com"), active_url(app));
            check("title-updates", active_title(app) == "Example Domain", active_title(app));
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check("loading-finished", !t.loading, "still loading");
            capture(app, "01-example");
            type_in_address(app, "https://example.org/");
        }
        4 => {
            check("second-nav", active_url(app).starts_with("https://example.org"), active_url(app));
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check("can-go-back", t.can_back && !t.can_forward, format!("{t:?}"));
            ui_js(app, "document.getElementById('back').click()");
        }
        5 => {
            check("back", active_url(app).starts_with("https://example.com"), active_url(app));
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check("can-go-forward", t.can_forward, format!("{t:?}"));
            app.handle(UserEvent::Shortcut(here(app), Shortcut::Forward));
        }
        6 => {
            check("forward-shortcut", active_url(app).starts_with("https://example.org"), active_url(app));
            // A real host the self-test has no use for: where the test hosts
            // are mapped, no name but those resolves, so this must fail.
            // (Step 7 reads the answer from the same document, which the
            // pushState below does not replace.)
            page_js(
                app,
                &format!(
                    "window.__live = 'pending'; \
                     fetch('{LIVE_HOST_URL}', {{ mode: 'no-cors', cache: 'no-store' }}).then(\
                     () => {{ window.__live = 'reached'; }}, () => {{ window.__live = 'blocked'; }}); \
                     history.pushState({{}}, '', '/pushed'); document.title = 'Pushed';"
                ),
            );
        }
        7 => {
            page_eval(
                app,
                "test-host-is-served-by-the-self-test",
                "document.documentElement.dataset.xbTestHost || 'none'",
                |r| check("test-host-is-served-by-the-self-test", r == "example.org", &r),
            );
            page_eval(app, "live-host-is-unreachable", "window.__live", |r| {
                check("live-host-is-unreachable", r == "blocked", format!("{r}: the fetch of {LIVE_HOST_URL}"));
            });
            check("pushstate-updates-url", active_url(app) == "https://example.org/pushed", active_url(app));
            check("script-title-updates", active_title(app) == "Pushed", active_title(app));
            page_js(app, "location.hash = 'frag';");
            let before = active_url(app);
            SAVED.with(|s| s.borrow_mut().push(app.win().tabs.len() as u32));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("javascript:document.title='pwned'".into())));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("file:///C:/Windows/win.ini".into())));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(r"C:\Windows\win.ini".into())));
            check("blocked-schemes-ignored", active_url(app) == before, active_url(app));
        }
        8 => {
            check("hash-updates-url", active_url(app) == "https://example.org/pushed#frag", active_url(app));
            check("javascript-did-not-run", active_title(app) == "Pushed", active_title(app));
            // An untrusted page tries every IPC path, and opens a popup from
            // its own load-time script (no user gesture). Note: host-side
            // ExecuteScript counts as a gesture, so the popup must come from
            // the page itself.
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                let _ = v.load_html(
                    "<!doctype html><title>Hostile</title><script>\
                     try { window.chrome.webview.postMessage('new'); } catch (e) {}\
                     try { window.chrome.webview.postMessage('quit'); } catch (e) {}\
                     try { window.ipc.postMessage('new'); } catch (e) {}\
                     window.open('https://example.net/');\
                     setTimeout(() => {\
                       window.open('https://example.net/?late');\
                       document.title = 'Hostile, done';\
                     }, 100);\
                     </script>",
                );
            }
        }
        9 => {
            let before = SAVED.with(|s| s.borrow()[0]);
            check("content-ipc-ignored", app.win().tabs.len() as u32 == before && !app.quit, app.win().tabs.len());
            check("script-popup-without-gesture-blocked", app.win().tabs.len() as u32 == before, app.win().tabs.len());
            page_js(
                app,
                "document.open(); document.write('<a id=l target=_blank href=\"https://example.com/?from=blank\" \
                 style=\"display:block;position:fixed;inset:0;font-size:40px\">big link</a>'); document.close();",
            );
        }
        10 => {
            SAVED.with(|s| s.borrow_mut().push(app.win().tabs.len() as u32));
            // Trusted (user-gesture) click inside our own webview via DevTools protocol.
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                cdp_click(v, 200.0, 200.0);
            }
        }
        11 => {
            let before = SAVED.with(|s| s.borrow()[1]);
            log(&format!("state {}", app.win().tabs.to_json()));
            check("target-blank-opens-tab", app.win().tabs.len() as u32 == before + 1, app.win().tabs.len());
            check("target-blank-url", active_url(app).contains("from=blank"), active_url(app));
            check("only-new-tab-visible", only_active_visible(app), "visibility mismatch");
            capture(app, "02-blank-target");
        }
        12 => {
            let a = app.win().tabs.active();
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NextTab));
            let b = app.win().tabs.active();
            app.handle(UserEvent::Shortcut(here(app), Shortcut::PrevTab));
            app.flush(); // what the event loop does after every pass
            check("ctrl-tab-cycles", a != b && app.win().tabs.active() == a, format!("{a:?} {b:?}"));
            check("cycle-visibility", only_active_visible(app), "visibility mismatch");
            // Switch latency on the real path: activate() puts the new tab on
            // screen (raise + show + focus); flush() then pushes the UI state
            // and does the deferred hide of the old view.
            let n = app.win().tabs.ids().count() as u32;
            let rounds = 10 * n;
            let (mut on_screen, mut total) = (Duration::ZERO, Duration::ZERO);
            for _ in 0..rounds {
                let next = app.win().tabs.cycle(1).unwrap();
                let t0 = std::time::Instant::now();
                app.activate(next);
                let t1 = std::time::Instant::now();
                app.flush();
                on_screen += t1 - t0;
                total += t0.elapsed();
            }
            let ms = |d: Duration| (d / rounds).as_secs_f64() * 1000.0;
            log(&format!(
                "INFO tab-switch {:.2} ms until the new tab is on screen, {:.2} ms incl. deferred hide ({n} tabs, {rounds} switches)",
                ms(on_screen),
                ms(total)
            ));
            check(
                "tab-switch-fast",
                on_screen / rounds < Duration::from_millis(16),
                format!("{:.2} ms", ms(on_screen)),
            );
            check(
                "switch-loop-visibility",
                only_active_visible(app) && app.win().tabs.active() == a,
                "visibility mismatch",
            );
        }
        13 => {
            // Resizing a minimized window does nothing, and every later layout
            // check would measure the 144x19 minimized frame. Something outside
            // the app can minimize it (observed once), so say so and restore.
            if app.win().window.is_minimized() {
                log("INFO window was minimized by something outside the selftest; restoring it");
                app.win().window.set_minimized(false);
            }
            app.win().window.set_inner_size(LogicalSize::new(820.0, 520.0));
        }
        14 => {
            let scale = app.win().window.scale_factor();
            let ui_b = app.win().ui.bounds().unwrap();
            let v = app.view(app.win().tabs.active().unwrap()).unwrap();
            let c = v.bounds().unwrap();
            let size = |s: wry::dpi::Size| s.to_logical::<f64>(scale);
            let pos = |p: wry::dpi::Position| p.to_logical::<f64>(scale);
            let (us, cs, cp) = (size(ui_b.size), size(c.size), pos(c.position));
            log(&format!(
                "INFO after resize: ui {}x{}, content at y={} {}x{}",
                us.width, us.height, cp.y, cs.width, cs.height
            ));
            let close = |a: f64, b: f64| (a - b).abs() <= 1.0;
            check("ui-resized", close(us.width, 820.0) && close(us.height, crate::app::UI_HEIGHT), format!("{us:?}"));
            check(
                "content-resized",
                close(cs.width, 820.0)
                    && close(cs.height, 520.0 - crate::app::UI_HEIGHT)
                    && close(cp.y, crate::app::UI_HEIGHT),
                format!("{cs:?} {cp:?}"),
            );
            capture(app, "03-resized");
            // Hidden tabs get correct bounds when shown.
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NextTab));
            let v = app.view(app.win().tabs.active().unwrap()).unwrap();
            let cs = size(v.bounds().unwrap().size);
            check(
                "hidden-tab-resized-on-show",
                close(cs.width, 820.0) && close(cs.height, 520.0 - crate::app::UI_HEIGHT),
                format!("{cs:?}"),
            );
            app.handle(UserEvent::Shortcut(here(app), Shortcut::PrevTab));
        }
        15 => {
            type_in_address(app, "rust programming language");
        }
        16 => {
            check(
                "search-duckduckgo",
                active_url(app).starts_with("https://duckduckgo.com/") && active_url(app).contains("rust"),
                active_url(app),
            );
            capture(app, "04-search");
            type_in_address(app, "https://httpbin.org/delay/8");
        }
        17 => {
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check("loading-flag-during-load", t.loading, "not loading");
            capture(app, "05-loading");
            ui_eval(
                app,
                "ui-shows-loading",
                "JSON.stringify({ reload: document.getElementById('reload').hasAttribute('data-loading'), \
                 bar: document.getElementById('loadbar').hasAttribute('data-on'), \
                 barOpacity: getComputedStyle(document.getElementById('loadbar')).opacity, \
                 stopShown: getComputedStyle(document.querySelector('#reload svg:last-child')).display })",
                |r| {
                    log(&format!("INFO ui-dom {r}"));
                    let ok = r.contains(r#""reload":true"#) && r.contains(r#""bar":true"#);
                    check("ui-shows-loading", ok, &r);
                },
            );
            ui_eval(
                app,
                "ui-tab-shows-loading-dot",
                "(() => { const t = document.querySelector('[role=tab][aria-selected=true]'); \
                 return `tab=${t.hasAttribute('data-loading')};dot=${getComputedStyle(t.querySelector('.dot')).display}`; })()",
                |r| check("ui-tab-shows-loading-dot", field(&r, "tab") == "true" && field(&r, "dot") == "block", &r),
            );
            ui_eval(
                app,
                "ui-stop-tooltip-promises-no-missing-shortcut",
                "document.getElementById('reload').title",
                |r| {
                    check("ui-stop-tooltip-promises-no-missing-shortcut", !r.contains("Esc"), &r);
                },
            );
            ui_js(app, "document.getElementById('reload').click()"); // reload button acts as stop while loading
        }
        18 => {
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check("stop", !t.loading, "still loading after stop");
        }
        19 => {
            let n = app.win().tabs.len();
            let id = app.win().tabs.active().unwrap();
            ui_js(app, &format!("document.querySelector('[data-id=\"{id}\"] .close').click()"));
            SAVED.with(|s| s.borrow_mut().push(n as u32));
        }
        20 => {
            let before = SAVED.with(|s| s.borrow()[2]);
            check("ui-close-button", app.win().tabs.len() as u32 == before - 1, app.win().tabs.len());
            while app.win().tabs.len() > 1 {
                press(app, vk::W, CTRL);
            }
            check("ctrl-w-closes", app.win().tabs.len() == 1 && !app.quit, app.win().tabs.len());
            app.win().window.set_inner_size(LogicalSize::new(1200.0, 800.0));
        }
        21 => {
            check("window-frameless", !app.win().window.is_decorated(), "window has native decorations");
            let registry = system_apps_dark();
            let dark = registry.unwrap_or(app.win().window.theme() == tao::window::Theme::Dark);
            match registry {
                Some(r) => check(
                    "window-theme-matches-system",
                    (app.win().window.theme() == tao::window::Theme::Dark) == r,
                    format!("tao={:?} registry dark={r}", app.win().window.theme()),
                ),
                // Not a skip: the check count must not depend on the machine.
                None => check("window-theme-matches-system", false, "system theme registry value unreadable"),
            }
            ui_eval(app, "ui-strip-height-matches-native", &ui_static_js(), move |r| {
                log(&format!("INFO ui-static {r}"));
                let h = crate::app::UI_HEIGHT;
                check("ui-strip-height-matches-native", num(&r, "strip_h") == h && num(&r, "doc_h") == h, &r);
                check(
                    "ui-chrome-controls-visible",
                    field(&r, "chrome") == "ok",
                    format!("not visible: {}", field(&r, "chrome")),
                );
                check(
                    "top-resize-handles-present",
                    field(&r, "res_n") == "3"
                        && num(&r, "res_top") == 0.0
                        && num(&r, "res_h") == 3.0
                        && num(&r, "res_w") == num(&r, "iw")
                        && field(&r, "res_hidden") == "false",
                    &r,
                );
                check("drag-region-present", ["tabs", "tabbar", "strip"].contains(&field(&r, "drag_el")), &r);
                check(
                    "ui-prefers-color-scheme-matches-system",
                    field(&r, "dark") == dark.to_string(),
                    format!("{r} system dark={dark}"),
                );
                // The strip's frame is the window's own background colour.
                let theme = if dark { tao::window::Theme::Dark } else { tao::window::Theme::Light };
                let (red, green, blue, _) = crate::app::background(theme);
                let want_bg = format!("rgb({red}, {green}, {blue})");
                check("ui-palette-matches-theme", field(&r, "bg") == want_bg, format!("{r} want {want_bg}"));
            });
            type_in_address(app, "example.com");
        }
        22 => {
            check(
                "reload-page-loaded",
                active_url(app).starts_with("https://example.com")
                    && !app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap().loading,
                active_url(app),
            );
            let url = active_url(app);
            ui_eval(
                app,
                "ui-tab-title-live",
                "(() => { const t = document.querySelector('[role=tab][aria-selected=true]'); \
                 return `title=${t.querySelector('.title').textContent};addr=${document.getElementById('address').value}`; })()",
                move |r| {
                    check("ui-tab-title-live", field(&r, "title") == "Example Domain", &r);
                    check("ui-address-shows-live-url", field(&r, "addr") == url, format!("{r} want {url}"));
                },
            );
            let dark = system_apps_dark().unwrap_or(app.win().window.theme() == tao::window::Theme::Dark);
            page_eval(
                app,
                "content-prefers-color-scheme-matches-system",
                "String(matchMedia('(prefers-color-scheme: dark)').matches)",
                move |r| {
                    check(
                        "content-prefers-color-scheme-matches-system",
                        r == dark.to_string(),
                        format!("page dark={r} system dark={dark}"),
                    );
                },
            );
            ui_js(app, CSP_PROBE_JS);
            page_js(app, CSP_PROBE_JS);
            page_js(app, "window.__m = 1;");
        }
        23 => {
            ui_eval(app, "csp-blocks-inline-event-handler", CSP_READ_JS, |r| {
                log(&format!("INFO csp-ui {r}"));
                check("csp-blocks-inline-event-handler", field(&r, "attr") == "no", &r);
                check("csp-blocks-inline-script", field(&r, "script") == "no", &r);
                // No eval check: code injected through ExecuteScript is exempt
                // from the page CSP (`eval=ran` above), so it cannot prove
                // anything. The absence of 'unsafe-eval' is a unit test in ui.rs.
                check("csp-blocks-network-from-ui", field(&r, "fetch") == "blocked", &r);
                check("csp-violations-reported", field(&r, "viol").contains("script-src"), &r);
            });
            // Control: the very same probe must succeed where no CSP applies,
            // otherwise "blocked" above would prove nothing.
            page_eval(app, "csp-probe-runs-in-unrestricted-page", CSP_READ_JS, |r| {
                log(&format!("INFO csp-page {r}"));
                check(
                    "csp-probe-runs-in-unrestricted-page",
                    field(&r, "attr") == "ran" && field(&r, "script") == "ran" && field(&r, "fetch") == "allowed",
                    &r,
                );
            });
            page_eval(
                app,
                "reload-setup-marker-and-fresh-navigation",
                "`m=${window.__m};nav=${performance.getEntriesByType('navigation')[0].type}`",
                |r| {
                    check(
                        "reload-setup-marker-and-fresh-navigation",
                        field(&r, "m") == "1" && field(&r, "nav") == "navigate",
                        &r,
                    );
                },
            );
        }
        24 => {
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check("reload-setup-page-idle", !t.loading, "still loading, the button would act as stop");
            ui_js(app, "document.getElementById('reload').click()");
        }
        25 => {
            page_eval(
                app,
                "reload-button-reloads-page",
                "`m=${window.__m};nav=${performance.getEntriesByType('navigation')[0].type}`",
                |r| {
                    check(
                        "reload-button-reloads-page",
                        field(&r, "m") == "undefined" && field(&r, "nav") == "reload",
                        &r,
                    );
                },
            );
            ui_eval(
                app,
                "ui-loading-indicator-clears-after-reload",
                "`reload=${document.getElementById('reload').hasAttribute('data-loading')};\
                 bar=${document.getElementById('loadbar').hasAttribute('data-on')}`",
                |r| {
                    check(
                        "ui-loading-indicator-clears-after-reload",
                        field(&r, "reload") == "false" && field(&r, "bar") == "false",
                        &r,
                    )
                },
            );
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check("loading-finished-after-reload", !t.loading, "still loading");
            page_js(app, "window.__m = 2;");
        }
        26 => {
            check("ctrl-r-maps-to-reload", press(app, vk::R, CTRL) == Some(Shortcut::Reload), "no mapping");
        }
        27 => {
            page_eval(
                app,
                "reload-shortcut-reloads-page",
                "`m=${window.__m};nav=${performance.getEntriesByType('navigation')[0].type}`",
                |r| {
                    check(
                        "reload-shortcut-reloads-page",
                        field(&r, "m") == "undefined" && field(&r, "nav") == "reload",
                        &r,
                    );
                },
            );
            type_in_address(app, "https://example.org/");
        }
        28 => {
            let t = app.win().tabs.get(app.win().tabs.active().unwrap()).unwrap();
            check(
                "history-setup-on-example-org",
                active_url(app).starts_with("https://example.org") && t.can_back,
                format!("{t:?}"),
            );
            ui_eval(
                app,
                "ui-back-button-enabled-fwd-disabled",
                "`back=${document.getElementById('back').disabled};fwd=${document.getElementById('forward').disabled}`",
                |r| {
                    check(
                        "ui-back-button-enabled-fwd-disabled",
                        field(&r, "back") == "false" && field(&r, "fwd") == "true",
                        &r,
                    )
                },
            );
            press(app, vk::LEFT, ALT);
        }
        29 => {
            check("alt-left-goes-back", active_url(app).starts_with("https://example.com"), active_url(app));
            ui_eval(
                app,
                "ui-forward-button-enabled-after-back",
                "`back=${document.getElementById('back').disabled};fwd=${document.getElementById('forward').disabled}`",
                |r| check("ui-forward-button-enabled-after-back", field(&r, "fwd") == "false", &r),
            );
            press(app, vk::RIGHT, ALT);
        }
        30 => {
            check("alt-right-goes-forward", active_url(app).starts_with("https://example.org"), active_url(app));
            // Typing in the address bar must not be overwritten by page URL changes.
            ui_js(
                app,
                "(() => { const a = document.getElementById('address'); a.focus(); a.value = 'typed-text'; \
                 a.dispatchEvent(new Event('input', { bubbles: true })); })()",
            );
            page_js(app, "history.pushState({}, '', '/p2');");
        }
        31 => {
            check("pushstate-url-reached-app", active_url(app) == "https://example.org/p2", active_url(app));
            ui_eval(app, "typed-address-survives-url-update", "document.getElementById('address').value", |r| {
                check("typed-address-survives-url-update", r == "typed-text", r);
            });
            // The typed text opens the suggestion list (its search row), which
            // the first Esc closes; the second puts the page's address back.
            ui_js(
                app,
                "(() => { const a = document.getElementById('address'); for (let i = 0; i < 2; i++) \
                 a.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })); })()",
            );
        }
        32 => {
            let url = active_url(app);
            ui_eval(app, "escape-restores-address-url", "document.getElementById('address').value", move |r| {
                check("escape-restores-address-url", r == url, format!("address={r} want {url}"));
            });
            // A refused navigation (Rust answers with xb.blocked()) must leave the
            // text for the user to fix, even when the page updates right after.
            // `data-blocked` (set by xb.blocked()) fades after 900 ms, so a latch
            // records the moment it appears (and the status line's text then, and
            // that it was emptied later); step 33 reads the latch, not the timer.
            ui_js(
                app,
                "(() => { const a = document.getElementById('address'); a.focus(); a.value = 'javascript:refused'; \
                 const box = document.getElementById('address-box'); window.__blocked = false; \
                 const say = document.getElementById('blocked-status'); window.__say = ''; window.__sayGone = false; \
                 new MutationObserver(() => { if (box.hasAttribute('data-blocked')) { window.__blocked = true; window.__say = say.textContent; } }) \
                 .observe(box, { attributes: true, attributeFilter: ['data-blocked'] }); \
                 new MutationObserver(() => { if (window.__say && !say.textContent) window.__sayGone = true; }) \
                 .observe(say, { childList: true, characterData: true, subtree: true }); \
                 a.dispatchEvent(new Event('input', { bubbles: true })); \
                 a.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true })); })()",
            );
            page_js(app, "history.pushState({}, '', '/p2b');");
        }
        33 => {
            check("pushstate-after-refusal-reached-app", active_url(app) == "https://example.org/p2b", active_url(app));
            // The latch proves Enter reached Rust and was refused (xb.blocked()),
            // not that Enter did nothing.
            ui_eval(
                app,
                "refused-navigation-keeps-typed-text",
                "`v=${document.getElementById('address').value};f=${document.activeElement.id};b=${window.__blocked};say=${window.__say};role=${document.getElementById('address').getAttribute('role')};exp=${document.getElementById('address').getAttribute('aria-expanded')}`",
                |r| {
                    check(
                        "refused-navigation-is-said-to-a-screen-reader",
                        field(&r, "say") == "That can't be done here.",
                        &r,
                    );
                    check(
                        "address-is-a-combobox-closed-at-rest",
                        field(&r, "role") == "combobox" && field(&r, "exp") == "false",
                        &r,
                    );
                    check(
                        "refused-navigation-keeps-typed-text",
                        field(&r, "v") == "javascript:refused"
                            && field(&r, "f") == "address"
                            && field(&r, "b") == "true",
                        &r,
                    );
                },
            );
            ui_js(app, "document.activeElement && document.activeElement.blur()");
            ui_eval(
                app,
                "ctrl-t-setup-address-unfocused",
                "document.activeElement ? document.activeElement.id : 'none'",
                |r| {
                    check("ctrl-t-setup-address-unfocused", r != "address", r);
                },
            );
            remember("t1", app.win().tabs.active().unwrap() as i64);
            press(app, vk::T, CTRL);
            app.flush(); // the deferred hide of the old view, as at the end of a loop pass
            let b1 = app.win().tabs.active().unwrap();
            let blank = app.win().tabs.get(b1).map(|t| t.url.as_str() == "about:blank").unwrap_or(false);
            check(
                "ctrl-t-opens-blank-tab",
                app.win().tabs.len() == 2 && b1 as i64 != recall("t1") && blank && only_active_visible(app),
                app.win().tabs.to_json(),
            );
            remember("b1", b1 as i64);
            press(app, vk::T, CTRL);
            remember("b2", app.win().tabs.active().unwrap() as i64);
            check("ctrl-t-opens-another-tab", app.win().tabs.len() == 3, app.win().tabs.len());
        }
        34 => {
            ui_eval(
                app,
                "ctrl-t-focuses-address-bar",
                "document.activeElement ? document.activeElement.id : 'none'",
                |r| {
                    check("ctrl-t-focuses-address-bar", r == "address", format!("activeElement={r}"));
                },
            );
            // Order is [t1, b1, b2] with b2 active. Three tabs, so previous
            // and next are different tabs.
            let (t1, b1, b2) = (recall("t1") as TabId, recall("b1") as TabId, recall("b2") as TabId);
            check(
                "shift-tab-setup-b2-active",
                app.win().tabs.active() == Some(b2),
                format!("{:?}", app.win().tabs.active()),
            );
            press(app, vk::TAB, CTRL_SHIFT);
            let a1 = app.win().tabs.active();
            press(app, vk::TAB, CTRL_SHIFT);
            let a2 = app.win().tabs.active();
            press(app, vk::TAB, CTRL_SHIFT);
            let a3 = app.win().tabs.active();
            press(app, vk::TAB, CTRL);
            let a4 = app.win().tabs.active();
            check(
                "ctrl-shift-tab-goes-to-previous-tab",
                a1 == Some(b1) && a2 == Some(t1),
                format!("{a1:?} {a2:?} want {b1} {t1}"),
            );
            check("ctrl-shift-tab-wraps-to-last-tab", a3 == Some(b2), format!("{a3:?} want {b2}"));
            check("ctrl-tab-wraps-to-first-tab", a4 == Some(t1), format!("{a4:?} want {t1}"));
            app.flush();
            check("shortcut-cycle-visibility", only_active_visible(app), "visibility mismatch");
        }
        35 => {
            ui_js(app, "document.activeElement && document.activeElement.blur()");
            ui_eval(
                app,
                "ctrl-l-setup-address-unfocused",
                "document.activeElement ? document.activeElement.id : 'none'",
                |r| {
                    check("ctrl-l-setup-address-unfocused", r != "address", r);
                },
            );
            check(
                "ctrl-l-maps-to-focus-address",
                press(app, vk::L, CTRL) == Some(Shortcut::FocusAddress),
                "no mapping",
            );
            ui_eval(
                app,
                "ctrl-l-focuses-and-selects-address",
                "(() => { const a = document.getElementById('address'); \
                 return `id=${document.activeElement.id};len=${a.value.length};s=${a.selectionStart};e=${a.selectionEnd}`; })()",
                |r| {
                    let len = num(&r, "len");
                    check(
                        "ctrl-l-focuses-and-selects-address",
                        field(&r, "id") == "address" && len > 0.0 && num(&r, "s") == 0.0 && num(&r, "e") == len,
                        &r,
                    );
                },
            );
            page_js(app, "history.pushState({}, '', '/p3');");
        }
        36 => {
            // The page changed its URL (pushState) after Ctrl+L selected the
            // address: the selection must still be intact and typing replaces it.
            let url = active_url(app);
            check("selection-setup-pushstate-reached-app", url.ends_with("/p3"), &url);
            // The refusal's message went with its red flash (900 ms; the steps
            // since have taken longer).
            ui_eval(
                app,
                "refused-navigation-message-clears",
                "`gone=${window.__sayGone};now=${document.getElementById('blocked-status').textContent}`",
                |r| {
                    check(
                        "refused-navigation-message-clears",
                        field(&r, "gone") == "true" && field(&r, "now").is_empty(),
                        &r,
                    );
                },
            );
            ui_eval(
                app,
                "focused-address-not-overwritten-by-url-update",
                "(() => { const a = document.getElementById('address'); \
                 const o = `v=${a.value};len=${a.value.length};s=${a.selectionStart};e=${a.selectionEnd};f=${document.activeElement.id}`; \
                 document.execCommand('insertText', false, 'z'); return `${o};after=${a.value}`; })()",
                |r| {
                    let len = num(&r, "len");
                    check(
                        "focused-address-not-overwritten-by-url-update",
                        field(&r, "f") == "address"
                            && len > 0.0
                            && num(&r, "s") == 0.0
                            && num(&r, "e") == len
                            && !field(&r, "v").ends_with("/p3"),
                        &r,
                    );
                    check("typing-replaces-selected-address", field(&r, "after") == "z", &r);
                },
            );
            // AltGr (= Ctrl+Alt) must never trigger a shortcut. First prove the
            // keys are live: each does map with its proper modifier.
            let live: &[(u32, Mods)] = &[
                (vk::T, CTRL),
                (vk::W, CTRL),
                (vk::L, CTRL),
                (vk::R, CTRL),
                (vk::TAB, CTRL),
                (vk::NEXT, CTRL),
                (vk::PRIOR, CTRL),
                (vk::F5, NONE),
                (vk::LEFT, ALT),
                (vk::RIGHT, ALT),
            ];
            let dead: Vec<u32> =
                live.iter().filter(|(k, m)| Shortcut::from_key(*k, *m).is_none()).map(|(k, _)| *k).collect();
            check("altgr-setup-keys-map-without-altgr", dead.is_empty(), format!("unmapped: {dead:x?}"));
            let state = |a: &App| (a.win().tabs.len(), a.win().tabs.active(), active_url(a));
            let before = state(app);
            let fired: Vec<u32> = live.iter().map(|(k, _)| *k).filter(|k| press(app, *k, ALTGR).is_some()).collect();
            check("altgr-triggers-no-shortcut", fired.is_empty() && state(app) == before, format!("fired {fired:x?}"));
            close_extra_tabs(app);
            check("extra-tabs-closed", app.win().tabs.len() == 1, app.win().tabs.len());
            let t1 = app.win().tabs.active().unwrap();
            remember("t1", t1 as i64);
            // A tab after the opener, so "placed right after the opener" differs
            // from "appended at the end".
            press(app, vk::T, CTRL);
            remember("b1", app.win().tabs.active().unwrap() as i64);
            app.activate(t1);
            // One full-width button per URL; each click calls window.open from
            // a trusted (CDP mouse) gesture. Six rows: five non-web, one https.
            let mut html = String::from("<!doctype html><title>Gesture</title><body style=\"margin:0\">");
            for (i, url) in GESTURE_URLS.iter().enumerate() {
                html.push_str(&format!(
                    "<button style=\"position:fixed;left:0;width:100%;top:{:.4}%;height:{:.4}%\" onclick=\"window.__c=(window.__c||0)+1; window.open('{url}')\">{i}</button>",
                    i as f64 * 100.0 / 6.0,
                    100.0 / 6.0,
                ));
            }
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                let _ = v.load_html(&html);
            }
        }
        37 => {
            remember("len", app.win().tabs.len() as i64);
            page_eval(
                app,
                "window-open-setup-page-loaded",
                "String(document.querySelectorAll('button').length)",
                |r| {
                    check("window-open-setup-page-loaded", r == "6", r);
                },
            );
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                for row in 0..5 {
                    cdp_click(v, 200.0, row_y(row)); // non-web schemes
                }
            }
        }
        38 => {
            eval(app.view(recall("t1") as TabId), "window-open-setup-clicks-reached-page", "String(window.__c)", |r| {
                check("window-open-setup-clicks-reached-page", r == "5", r)
            });
            check(
                "gesture-window-open-non-web-schemes-blocked",
                app.win().tabs.len() as i64 == recall("len"),
                format!("{} ({:?})", app.win().tabs.to_json(), &GESTURE_URLS[..5]),
            );
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                cdp_click(v, 200.0, row_y(5)); // https
            }
        }
        39 => {
            let t1 = recall("t1") as TabId;
            // The new tab is active now; the click counter lives in the opener.
            eval(app.view(t1), "window-open-setup-last-click-reached-page", "String(window.__c)", |r| {
                check("window-open-setup-last-click-reached-page", r == "6", r)
            });
            let order: Vec<TabId> = app.win().tabs.ids().collect();
            check(
                "window-open-with-gesture-opens-tab",
                app.win().tabs.len() as i64 == recall("len") + 1,
                app.win().tabs.to_json(),
            );
            check("window-open-tab-has-requested-url", active_url(app).contains("from=window-open"), active_url(app));
            check(
                "window-open-tab-placed-after-opener",
                order.len() == 3
                    && order[0] == t1
                    && Some(order[1]) == app.win().tabs.active()
                    && order[2] == recall("b1") as TabId,
                format!("{order:?} active {:?} (want [{t1}, new, {}])", app.win().tabs.active(), recall("b1")),
            );
            check("window-open-tab-active-and-visible", only_active_visible(app), "visibility mismatch");
            close_extra_tabs(app);
        }
        40 => {
            check("window-open-extra-tab-closed", app.win().tabs.len() == 1, app.win().tabs.len());
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                let _ = v.load_html(
                    "<!doctype html><title><img src=x onerror=window.__pwn=1></title><body>hostile title</body>",
                );
            }
        }
        41 => {
            check("hostile-title-reached-app", active_title(app).starts_with("<img"), active_title(app));
            ui_eval(
                app,
                "hostile-title-rendered-as-text-not-html",
                "(() => { const t = document.querySelector('[role=tab][aria-selected=true] .title'); \
                 return `imgs=${document.querySelectorAll('#tabs img:not(.icon)').length};pwn=${typeof window.__pwn};text=${t.textContent}`; })()",
                |r| {
                    check(
                        "hostile-title-rendered-as-text-not-html",
                        field(&r, "imgs") == "0"
                            && field(&r, "pwn") == "undefined"
                            && field(&r, "text").contains("<img"),
                        &r,
                    );
                },
            );
            // The UI webview must not be steerable away from its own origin or
            // into popups, even by script running inside it.
            remember("len", app.win().tabs.len() as i64);
            ui_js(app, "window.__w = window.open('https://example.org/'); location.href = 'https://example.com/';");
        }
        42 => {
            ui_eval(app, "ui-cannot-navigate-away", "`href=${location.href};xb=${typeof window.xb}`", |r| {
                check(
                    "ui-cannot-navigate-away",
                    crate::ui::is_ui_origin(field(&r, "href")) && field(&r, "xb") == "object",
                    &r,
                );
            });
            // Denied popups return null; an allowed one would be a real window
            // (which is not a tab, so the tab count alone would not notice).
            ui_eval(app, "ui-window-open-denied", "String(window.__w)", |r| {
                check("ui-window-open-denied", r == "null", format!("window.open returned {r}"))
            });
            check(
                "ui-window-open-opens-no-tab",
                app.win().tabs.len() as i64 == recall("len"),
                app.win().tabs.to_json(),
            );
            remember("base", app.win().tabs.len() as i64);
            for _ in 0..29 {
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
            }
            app.flush();
            check(
                "many-tabs-opened",
                app.win().tabs.len() == 30 && app.win().views.len() == 30,
                format!("{} tabs {} views", app.win().tabs.len(), app.win().views.len()),
            );
        }
        43 => {
            let (n, active) = (app.win().tabs.len(), app.win().tabs.active().unwrap_or(0));
            capture(app, "06-30-tabs-1200");
            ui_eval(app, "many-tabs-ui-lists-every-tab", &tab_strip_js(), move |r| {
                log(&format!("INFO tab-strip-1200 {r}"));
                check(
                    "many-tabs-ui-lists-every-tab",
                    num(&r, "n") == n as f64 && num(&r, "selected") == 1.0 && field(&r, "sel_id") == active.to_string(),
                    &r,
                );
                // 30 tabs do not fit at 1200 px either: the list scrolls (with
                // its arrows), the zone and the strip never overflow.
                check(
                    "many-tabs-list-scrolls-strip-does-not",
                    num(&r, "over") > 0.0
                        && field(&r, "ovf") == "true"
                        && field(&r, "arrows") == "true"
                        && num(&r, "zover") <= 0.0
                        && num(&r, "sover") <= 0.0
                        && num(&r, "leak") == 0.0,
                    &r,
                );
                check("many-tabs-keep-minimum-width", num(&r, "minw") >= 36.0, &r);
                check("many-tabs-active-tab-scrolled-into-view", field(&r, "sel_vis") == "true", &r);
                check("many-tabs-new-tab-button-visible", field(&r, "newtab") == "true", &r);
                check("many-tabs-window-buttons-visible", field(&r, "win") == "true", &r);
            });
            app.win().window.set_inner_size(LogicalSize::new(820.0, 520.0));
        }
        44 => {
            capture(app, "06-30-tabs-820");
            let native = app.win().window.inner_size().to_logical::<f64>(app.win().window.scale_factor());
            log(&format!("INFO tab-strip-820 native window {}x{}", native.width, native.height));
            ui_eval(app, "many-tabs-820px-window-buttons-visible", &tab_strip_js(), |r| {
                log(&format!("INFO tab-strip-820 {r}"));
                // iw proves the resize reached the UI; otherwise this measured 1200 px.
                check(
                    "many-tabs-820px-window-buttons-visible",
                    num(&r, "iw") == 820.0 && field(&r, "win") == "true",
                    &r,
                );
                check(
                    "many-tabs-820px-no-overflow",
                    field(&r, "arrows") == "true"
                        && num(&r, "minw") >= 36.0
                        && num(&r, "zover") <= 0.0
                        && num(&r, "sover") <= 0.0
                        && num(&r, "leak") == 0.0,
                    &r,
                );
                check("many-tabs-820px-new-tab-visible", field(&r, "newtab") == "true", &r);
                check(
                    "many-tabs-820px-active-tab-identifiable",
                    field(&r, "sel_vis") == "true" && num(&r, "sel_w") >= 24.0,
                    &r,
                );
                check("many-tabs-820px-drag-area", ["tabs", "tabbar", "strip"].contains(&field(&r, "drag_el")), &r);
            });
            let target = app.win().tabs.ids().nth(4).unwrap();
            remember("click", target as i64);
            ui_js(
                app,
                &format!(
                    "document.querySelector('[data-id=\"{target}\"]').dispatchEvent(new MouseEvent('mousedown', {{ button: 0, bubbles: true }}))"
                ),
            );
            // The narrowest window.
            app.win().window.set_inner_size(LogicalSize::new(MIN_W, 240.0));
        }
        45 => {
            let target = recall("click") as TabId;
            check(
                "ui-tab-click-activates",
                app.win().tabs.active() == Some(target),
                format!("{:?} want {target}", app.win().tabs.active()),
            );
            check("ui-tab-click-shows-only-that-view", only_active_visible(app), "visibility mismatch");
            // 30 tabs at the narrowest window.
            capture(app, "07-30-tabs-min-width");
            ui_eval(app, "many-tabs-min-width-window-is-minimum", &tab_strip_js(), |r| {
                log(&format!("INFO tab-strip-min {r}"));
                check("many-tabs-min-width-window-is-minimum", num(&r, "iw") == MIN_W, &r);
                check(
                    "many-tabs-min-width-no-overflow",
                    field(&r, "arrows") == "true"
                        && num(&r, "minw") >= 36.0
                        && num(&r, "zover") <= 0.0
                        && num(&r, "sover") <= 0.0
                        && num(&r, "leak") == 0.0,
                    &r,
                );
                check("many-tabs-min-width-chrome-visible", field(&r, "chrome") == "ok", &r);
                check("many-tabs-min-width-new-tab-visible", field(&r, "newtab") == "true", &r);
                check(
                    "many-tabs-min-width-active-tab-identifiable",
                    field(&r, "sel_vis") == "true" && num(&r, "sel_w") >= 24.0,
                    &r,
                );
                check("many-tabs-min-width-drag-area", ["tabs", "tabbar", "strip"].contains(&field(&r, "drag_el")), &r);
            });
            // Every one of the 30 tabs can be brought into view with the mouse.
            ui_eval(app, "many-tabs-min-width-every-tab-reachable", &reach_js(), |r| {
                log(&format!("INFO tab-reach-min {r}"));
                check(
                    "many-tabs-min-width-every-tab-reachable",
                    num(&r, "n") == 30.0
                        && num(&r, "seen") == 30.0
                        && field(&r, "arrows") == "true"
                        && field(&r, "start") == "true"
                        && field(&r, "end") == "true",
                    &r,
                );
            });
            ui_eval(app, "tabs-aria-structure", TAB_KEYS_JS, |r| {
                log(&format!("INFO tab-keys {r}"));
                check(
                    "tabs-aria-structure",
                    field(&r, "list_role") == "tablist"
                        && field(&r, "only_tabs") == "true"
                        && field(&r, "plus_outside") == "true"
                        && field(&r, "close_btns") == "true"
                        && field(&r, "named") == "true",
                    &r,
                );
                check(
                    "tabs-roving-tabindex",
                    field(&r, "tab0") == "1" && field(&r, "sel_is_tab0") == "true" && field(&r, "others_m1") == "true",
                    &r,
                );
                check(
                    "tab-arrow-home-end-move-focus-only",
                    ["right", "left", "home", "end", "wrap", "sel_kept"].iter().all(|k| field(&r, k) == "true"),
                    &r,
                );
            });
            // Keyboard: Enter on a focused tab activates it, Delete closes one.
            let (enter, del) = (app.win().tabs.ids().nth(6).unwrap(), app.win().tabs.ids().nth(8).unwrap());
            remember("enter", enter as i64);
            remember("del", del as i64);
            let key = |id: TabId, k: &str| {
                format!(
                    "(() => {{ const t = document.querySelector('[data-id=\"{id}\"]'); t.focus(); \
                     t.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{k}', bubbles: true, cancelable: true }})); }})()"
                )
            };
            ui_js(
                app,
                &format!(
                    "document.querySelector('[data-id=\"{target}\"]').dispatchEvent(new MouseEvent('auxclick', {{ button: 1, bubbles: true }}))"
                ),
            );
            ui_js(app, &key(enter, "Enter"));
            ui_js(app, &key(del, "Delete"));
        }
        46 => {
            let target = recall("click") as TabId;
            check(
                "middle-click-closes-tab",
                app.win().tabs.get(target).is_none(),
                format!("{} tabs {} views", app.win().tabs.len(), app.win().views.len()),
            );
            check(
                "keyboard-enter-activates-tab",
                app.win().tabs.active() == Some(recall("enter") as TabId),
                format!("{:?} want {}", app.win().tabs.active(), recall("enter")),
            );
            check(
                "keyboard-delete-closes-tab",
                app.win().tabs.get(recall("del") as TabId).is_none(),
                app.win().tabs.to_json(),
            );
            check(
                "tab-closes-settled",
                app.win().tabs.len() == 28 && app.win().views.len() == 28,
                format!("{} tabs {} views", app.win().tabs.len(), app.win().views.len()),
            );
            // The Delete key on two inactive tabs of the settled strip (DOM order is
            // the tab order):
            //  - `held`: a repeated keydown (key held down) must close nothing;
            //  - `inactive`: closed, and keyboard focus must still be on its next
            //    neighbour once the new state has rendered (step 47 reads it), with
            //    no tab element moved: a moved element loses focus.
            // The UI messages are handled before the next step, which checks the state.
            let ids: Vec<TabId> = app.win().tabs.ids().collect();
            let (Some(&held), Some(&inactive), Some(&inactive_next)) = (ids.get(12), ids.get(1), ids.get(2)) else {
                return check("keyboard-delete-has-tabs-to-use", false, app.win().tabs.to_json());
            };
            remember("del-held", held as i64);
            remember("del-inactive", inactive as i64);
            ui_js(
                app,
                &format!(
                    "(() => {{ const q = (id) => document.querySelector('[data-id=\"' + id + '\"]'); \
                     const key = (id, repeat) => {{ const t = q(id); t.focus(); \
                     t.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Delete', repeat, bubbles: true, cancelable: true }})); }}; \
                     window.__nbr = q({inactive_next}); window.__added = 0; \
                     window.__obs = new MutationObserver((ms) => {{ for (const m of ms) window.__added += m.addedNodes.length; }}); \
                     window.__obs.observe(document.getElementById('tablist'), {{ childList: true }}); \
                     key({held}, true); \
                     key({inactive}, false); }})()"
                ),
            );
        }
        47 => {
            let (held, inactive) = (recall("del-held") as TabId, recall("del-inactive") as TabId);
            check(
                "keyboard-delete-repeat-closes-nothing",
                app.win().tabs.get(held).is_some() && app.win().views.iter().any(|(id, _)| *id == held),
                app.win().tabs.to_json(),
            );
            check(
                "keyboard-delete-inactive-tab-closes-it",
                app.win().tabs.get(inactive).is_none(),
                app.win().tabs.to_json(),
            );
            // Read after the state has rendered. The neighbour keeps focus only if
            // the render leaves every remaining tab element where it is.
            ui_eval(
                app,
                "keyboard-delete-inactive-tab-keeps-neighbour-focus",
                "(() => { window.__obs.takeRecords(); window.__obs.disconnect(); \
                 return 'focus=' + (document.activeElement === window.__nbr && window.__nbr.isConnected) \
                 + ';added=' + window.__added + ';n=' + document.querySelectorAll('[role=tab]').length; })()",
                |r| {
                    check("keyboard-delete-inactive-tab-keeps-neighbour-focus", field(&r, "focus") == "true", &r);
                    check(
                        "closing-a-tab-moves-no-other-tab-element",
                        field(&r, "n") == "27" && field(&r, "added") == "0",
                        &r,
                    );
                },
            );
            // The active tab: closed, and the next tab becomes active. Checked on
            // state only (page focus goes to the content webview), in the next step.
            let ids: Vec<TabId> = app.win().tabs.ids().collect();
            let active = app.win().tabs.active();
            let next = active.and_then(|a| ids.iter().position(|&i| i == a)).and_then(|at| ids.get(at + 1)).copied();
            let (Some(active), Some(next)) = (active, next) else {
                return check("keyboard-delete-active-has-next-tab", false, app.win().tabs.to_json());
            };
            remember("del-active", active as i64);
            remember("del-next", next as i64);
            ui_js(
                app,
                &format!(
                    "(() => {{ const t = document.querySelector('[data-id=\"{active}\"]'); t.focus(); \
                     t.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Delete', bubbles: true, cancelable: true }})); }})()"
                ),
            );
        }
        48 => {
            let (active, next) = (recall("del-active") as TabId, recall("del-next") as TabId);
            check(
                "keyboard-delete-active-tab-activates-neighbour",
                app.win().tabs.get(active).is_none()
                    && app.win().tabs.active() == Some(next)
                    && app.win().tabs.len() == 26,
                format!("active {:?} want {next}: {}", app.win().tabs.active(), app.win().tabs.to_json()),
            );
            // Real (CDP) mouse input on the far end of the strip, still at the
            // minimum width: scroll there with the arrow, note where it is.
            set_spot([f64::NAN; 4]);
            let far = order(app).last().map_or(-1, |&id| id as i64);
            remember("far", far);
            ui_eval(app, "strip-scrolled-to-the-end", SCROLL_END_JS, move |r| {
                log(&format!("INFO strip-end {r}"));
                set_spot([num(&r, "x"), num(&r, "y"), num(&r, "wx"), num(&r, "wy")]);
                check("strip-scrolled-to-the-end", field(&r, "id") == far.to_string() && num(&r, "x") < MIN_W, &r);
            });
        }
        49 => {
            let [x, y, ..] = spot();
            check("strip-far-tab-has-a-point", x.is_finite() && y.is_finite(), format!("{x},{y}"));
            cdp_click(&app.win().ui, x, y);
        }
        50 => {
            let far = recall("far") as TabId;
            check(
                "strip-real-click-activates-far-tab",
                app.win().tabs.active() == Some(far),
                format!("{:?} want {far}", app.win().tabs.active()),
            );
            // Wheel up over the list scrolls it back toward the start.
            let [_, _, wx, wy] = spot();
            cdp_wheel(&app.win().ui, wx, wy, -400.0);
        }
        51 => {
            ui_eval(
                app,
                "strip-wheel-scrolls-tabs",
                "(() => { const l = document.getElementById('tablist'); return `sl=${l.scrollLeft};max=${l.scrollWidth - l.clientWidth}`; })()",
                |r| {
                    check(
                        "strip-wheel-scrolls-tabs",
                        num(&r, "max") > 0.0 && num(&r, "sl") < num(&r, "max") - 100.0,
                        &r,
                    )
                },
            );
            close_extra_tabs(app);
            app.win().window.set_inner_size(LogicalSize::new(1200.0, 800.0));
        }
        52 => {
            check(
                "many-tabs-closed-back-down",
                app.win().tabs.len() == 1 && app.win().views.len() == 1 && only_active_visible(app),
                format!("{} tabs {} views", app.win().tabs.len(), app.win().views.len()),
            );
            ui_eval(app, "ui-tab-strip-follows-closes", &tab_strip_js(), |r| {
                check(
                    "ui-tab-strip-follows-closes",
                    num(&r, "n") == 1.0 && num(&r, "selected") == 1.0 && num(&r, "over") <= 0.0,
                    &r,
                );
            });
            let size = app.win().window.inner_size();
            remember("w", size.width as i64);
            remember("h", size.height as i64);
            check(
                "window-starts-unmaximized",
                !app.win().window.is_maximized() && !app.win().window.is_minimized(),
                "unexpected window state",
            );
            ui_js(app, "document.getElementById('max').click()");
        }
        53 => {
            check("ui-max-button-maximizes", app.win().window.is_maximized(), "not maximized");
            ui_eval(
                app,
                "ui-max-button-shows-restore-state",
                "`max=${document.getElementById('max').hasAttribute('data-max')};res_hidden=${document.getElementById('resizer').hidden};\
                 label=${document.getElementById('max').getAttribute('aria-label')};title=${document.getElementById('max').title}`",
                |r| {
                    check("ui-max-button-shows-restore-state", field(&r, "max") == "true", &r);
                    check(
                        "ui-max-button-name-follows-its-title",
                        field(&r, "label") == "Restore" && field(&r, "label") == field(&r, "title"),
                        &r,
                    );
                    check("top-resize-handles-hidden-when-maximized", field(&r, "res_hidden") == "true", &r);
                },
            );
            let (w, h) = logical_size(app);
            let scale = app.win().window.scale_factor();
            let c = app.view(app.win().tabs.active().unwrap()).unwrap().bounds().unwrap();
            let cs = c.size.to_logical::<f64>(scale);
            check(
                "content-follows-maximize",
                (cs.width - w).abs() <= 1.0 && (cs.height - (h - crate::app::UI_HEIGHT)).abs() <= 1.0,
                format!("content {cs:?} window {w}x{h}"),
            );
            ui_js(app, "document.getElementById('max').click()");
        }
        54 => {
            let size = app.win().window.inner_size();
            check("ui-max-button-restores", !app.win().window.is_maximized(), "still maximized");
            check(
                "restore-returns-original-size",
                (size.width as i64 - recall("w")).abs() <= 2 && (size.height as i64 - recall("h")).abs() <= 2,
                format!("{}x{} want {}x{}", size.width, size.height, recall("w"), recall("h")),
            );
            ui_eval(
                app,
                "ui-max-button-resets-state",
                "`max=${document.getElementById('max').hasAttribute('data-max')};res_hidden=${document.getElementById('resizer').hidden}`",
                |r| {
                    check(
                        "ui-max-button-resets-state",
                        field(&r, "max") == "false" && field(&r, "res_hidden") == "false",
                        &r,
                    )
                },
            );
            // Double-click on empty strip space maximizes (a single mousedown
            // there would start an OS drag loop, which needs a real mouse).
            ui_js(
                app,
                "document.getElementById('tabs').dispatchEvent(new MouseEvent('mousedown', \
                 { button: 0, detail: 2, bubbles: true, cancelable: true }))",
            );
        }
        55 => {
            check("strip-double-click-maximizes", app.win().window.is_maximized(), "not maximized");
            ui_js(app, "document.getElementById('max').click()");
        }
        56 => {
            check(
                "window-restored-before-minimize",
                !app.win().window.is_maximized() && !app.win().window.is_minimized(),
                "unexpected window state",
            );
            ui_js(app, "document.getElementById('min').click()");
        }
        57 => {
            check("ui-min-button-minimizes", app.win().window.is_minimized(), "not minimized");
            app.win().window.set_minimized(false);
        }
        58 => {
            check("window-restores-from-minimize", !app.win().window.is_minimized(), "still minimized");
            app.win().window.set_inner_size(LogicalSize::new(MIN_W, 240.0));
        }
        59 => {
            let (w, h) = logical_size(app);
            log(&format!("INFO minimum window {w}x{h}"));
            // set_inner_size is not clamped, so ask the OS what `with_min_inner_size`
            // configured: the narrowest width a user can drag the window to.
            let track = min_track_width(app);
            check(
                "window-min-width-is-configured",
                (MIN_W..=MIN_W + 40.0).contains(&track),
                format!("OS minimum track width {track}, want {MIN_W}"),
            );
            ui_eval(app, "min-size-iw-is-minimum", &ui_static_js(), |r| {
                log(&format!("INFO ui-static-min {r}"));
                check("min-size-iw-is-minimum", num(&r, "iw") == MIN_W, &r);
                check(
                    "min-size-chrome-complete",
                    field(&r, "chrome") == "ok",
                    format!("not visible: {}", field(&r, "chrome")),
                );
                check("min-size-drag-area", ["tabs", "tabbar", "strip"].contains(&field(&r, "drag_el")), &r);
                check("min-size-active-tab-visible", field(&r, "sel_vis") == "true" && num(&r, "sel_w") >= 24.0, &r);
                check("min-size-address-box-usable", num(&r, "addr_w") >= 100.0, &r);
            });
            app.win().window.set_inner_size(LogicalSize::new(1200.0, 800.0));
        }
        60 => {
            press(app, vk::T, CTRL);
            app.flush();
            check("window-title-blank-tab", app.win().window.title() == "Taser", app.win().window.title());
            let sets = app.win().title_sets;
            app.mark_dirty();
            app.flush();
            check(
                "window-title-not-reset-when-unchanged",
                app.win().title_sets == sets,
                format!("{} -> {}", sets, app.win().title_sets),
            );
            // A fresh tab (no input ever) whose own script starts unmuted audio:
            // Chromium's default policy refuses it without a user gesture.
            // Not a new tab page any more: writing that page in runs a script,
            // which is a gesture, and whether it lands before this load was
            // a race (`newtab::fill`).
            if let Some(t) = app.win().tabs.active().and_then(|id| app.win_mut().tabs.get_mut(id)) {
                t.new_tab_page = false;
            }
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                let _ = v.load_html(AUTOPLAY_HTML);
            }
        }
        61 => {
            page_eval(app, "autoplay-without-gesture-refused", "String(window.__ap)", |r| {
                check("autoplay-without-gesture-refused", r == "NotAllowedError", format!("play() -> {r}"));
            });
            remember("len", app.win().tabs.len() as i64);
            remember("ap", app.win().tabs.active().unwrap() as i64);
            // ExecuteScript counts as a user gesture, so this opens a tab.
            page_js(app, "window.open('https://example.com/?from=close')");
        }
        62 => {
            let (ap, popup) = (recall("ap") as TabId, app.win().tabs.active().unwrap());
            remember("popup", popup as i64);
            check(
                "close-test-popup-opened",
                app.win().tabs.len() as i64 == recall("len") + 1
                    && popup != ap
                    && active_url(app).contains("from=close"),
                app.win().tabs.to_json(),
            );
            let want = format!("{} - Taser", active_title(app));
            check(
                "window-title-follows-active-tab",
                app.win().window.title() == want && active_title(app) == "Example Domain",
                app.win().window.title(),
            );
            let sets = app.win().title_sets;
            app.activate(ap);
            app.flush();
            let on_blank = app.win().window.title();
            app.activate(popup);
            app.flush();
            let back = app.win().window.title();
            app.mark_dirty();
            app.flush();
            check(
                "window-title-follows-tab-switch",
                on_blank == "Taser" && back == want,
                format!("{on_blank:?} then {back:?}"),
            );
            check(
                "window-title-set-only-on-change",
                app.win().title_sets == sets + 2,
                format!("{} sets for 2 changes", app.win().title_sets - sets),
            );
            page_js(app, "document.title = 'Renamed page'");
        }
        63 => {
            check(
                "window-title-follows-page-title",
                app.win().window.title() == "Renamed page - Taser",
                app.win().window.title(),
            );
            remember("len", app.win().tabs.len() as i64);
            remember("closed", app.closed.len() as i64);
            page_js(app, "window.close()");
        }
        64 => {
            let popup = recall("popup") as TabId;
            check(
                "window-close-removes-tab",
                app.win().tabs.get(popup).is_none()
                    && app.view(popup).is_none()
                    && app.win().tabs.len() as i64 == recall("len") - 1,
                app.win().tabs.to_json(),
            );
            // Not something Ctrl+Shift+T brings back (only the user's own closes are).
            check(
                "page-window-close-not-remembered",
                app.closed.len() as i64 == recall("closed")
                    && !app.closed.newest().is_some_and(|u| u.contains("from=close")),
                format!("{} remembered, newest {:?}", app.closed.len(), app.closed.newest()),
            );
            check(
                "window-close-app-healthy",
                !app.quit && app.win().tabs.active() == Some(recall("ap") as TabId) && only_active_visible(app),
                format!("quit {} active {:?}", app.quit, app.win().tabs.active()),
            );
            // The strip's, the tabs' and, once it is built, the overlay's.
            let hosts = host_windows(app);
            let overlay = usize::from(app.win().overlay.view().is_some());
            check(
                "window-close-leaves-no-stray-host-window",
                hosts == app.win().views.len() + 1 + overlay,
                format!("{hosts} child windows, {} views + UI + {overlay} overlay", app.win().views.len()),
            );
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("http://xb.ui/index.html".into())));
        }
        65 => {
            // Refused before it starts: the old page stays (no network error page).
            page_eval(
                app,
                "content-cannot-load-ui-origin",
                "`href=${location.href};xb=${typeof window.xb};title=${document.title}`",
                |r| {
                    check(
                        "content-cannot-load-ui-origin",
                        !crate::ui::is_ui_url(field(&r, "href"))
                            && field(&r, "xb") == "undefined"
                            && field(&r, "title") == "Autoplay",
                        &r,
                    );
                },
            );
            check("address-bar-drops-refused-ui-url", !crate::ui::is_ui_url(&active_url(app)), active_url(app));
            check(
                "refused-ui-url-leaves-tab-not-loading",
                app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| !t.loading),
                app.win().tabs.to_json(),
            );
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                let _ = v.load_html(
                    "<!doctype html><title>Frames</title><iframe id=f src=\"http://xb.ui/index.html\"></iframe><script>\
                     window.__alive = 1; setTimeout(() => { location.href = 'https://xb.ui/js/core.js'; }, 300);</script>",
                );
            }
        }
        66 => {
            page_eval(
                app,
                "content-script-cannot-navigate-to-ui-host",
                "`alive=${window.__alive};href=${location.href};frame=${(() => { \
                 try { return document.getElementById('f').contentWindow.location.href; } catch (e) { return 'cross-origin'; } })()}`",
                |r| {
                    check(
                        "content-script-cannot-navigate-to-ui-host",
                        field(&r, "alive") == "1" && !crate::ui::is_ui_url(field(&r, "href")),
                        &r,
                    );
                    check("content-frame-cannot-load-ui-host", field(&r, "frame") == "about:blank", &r);
                },
            );
            // A renderer dies mid-load: the tab stays and stops spinning.
            let id = app.win().tabs.active().unwrap();
            remember("crashed", id as i64);
            if let Some(t) = app.win_mut().tabs.get_mut(id) {
                t.loading = true;
            }
            if let Some(v) = app.view(id) {
                cdp(v, "Page.crash", "{}");
            }
        }
        67 => {
            let id = recall("crashed") as TabId;
            check(
                "content-crash-keeps-tab-not-loading",
                app.win().tabs.get(id).is_some_and(|t| !t.loading) && app.view(id).is_some(),
                app.win().tabs.to_json(),
            );
            check(
                "content-crash-app-healthy",
                !app.quit && app.fatal.is_none() && app.win().ui_ready,
                format!("quit {} ui_ready {}", app.quit, app.win().ui_ready),
            );
            // The strip is not ready until the page that replaces the crashed
            // one says so (step 68's gate): `ui_ready` is true until the
            // crash is reported, which is the moment it would open too soon.
            remember("ui-tabs", app.win().tabs.len() as i64);
            remember("ui-active", i64::from(app.win().tabs.active().unwrap_or(0)));
            app.win_mut().ui_ready = false;
            cdp(&app.win().ui, "Page.crash", "{}");
        }
        68 => {
            check(
                "ui-crash-reloads-ui",
                app.win().ui_ready && !app.quit && app.fatal.is_none(),
                format!("ui_ready {} quit {}", app.win().ui_ready, app.quit),
            );
            let (n, active) = (app.win().tabs.len(), app.win().tabs.active().unwrap_or(0));
            ui_eval(app, "ui-crash-rerenders-tabs", &tab_strip_js(), move |r| {
                check(
                    "ui-crash-rerenders-tabs",
                    num(&r, "n") == n as f64 && field(&r, "sel_id") == active.to_string(),
                    &r,
                );
            });
            close_extra_tabs(app);
        }
        // Strip features on a fresh row of four tabs [a, b, c, d].
        69 => {
            // Earlier steps closed tabs too; start from an empty reopen stack.
            app.closed = Default::default();
            for _ in 0..3 {
                press(app, vk::T, CTRL);
            }
            app.flush();
            let ids = order(app);
            check(
                "strip-test-tabs-opened",
                ids.len() == 4 && app.win().tabs.active() == ids.last().copied(),
                app.win().tabs.to_json(),
            );
            let [a, b, c, d] = ids[..] else { return };
            for (k, id) in [("sa", a), ("sb", b), ("sc", c), ("sd", d)] {
                remember(k, id as i64);
            }
            // d gets a web page (for the icon and for Ctrl+Shift+T).
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?reopen=1".into())));
            let mut jump = |key: u32| {
                press(app, key, CTRL);
                app.win().tabs.active()
            };
            let (one, three, eight, nine) = (jump(0x31), jump(0x33), jump(0x38), jump(0x39));
            let got = format!("{one:?} {three:?} {eight:?} {nine:?} for [{a}, {b}, {c}, {d}]");
            check("ctrl-1-selects-first-tab", one == Some(a), &got);
            check("ctrl-3-selects-third-tab", three == Some(c), &got);
            check("ctrl-8-past-the-last-tab-does-nothing", eight == Some(c), &got);
            check("ctrl-9-selects-last-tab", nine == Some(d), &got);
        }
        70 => {
            let [a, b, c, d] = ["sa", "sb", "sc", "sd"].map(|k| recall(k) as TabId);
            check(
                "strip-test-page-loaded",
                tab_url(app, d).contains("reopen=1") && app.win().tabs.active() == Some(d),
                tab_url(app, d),
            );
            page_js(
                app,
                &format!(
                    "(() => {{ const l = document.createElement('link'); l.rel = 'icon'; l.href = '{ICON_PNG}'; document.head.appendChild(l); }})()"
                ),
            );
            press(app, vk::PRIOR, CTRL_SHIFT);
            let moved_left = order(app);
            press(app, vk::NEXT, CTRL_SHIFT);
            // Already the last tab: nothing.
            press(app, vk::NEXT, CTRL_SHIFT);
            let moved_back = order(app);
            check("ctrl-shift-pgup-moves-tab-left", moved_left == [a, b, d, c], format!("{moved_left:?}"));
            check(
                "ctrl-shift-pgdn-moves-tab-right-up-to-the-end",
                moved_back == [a, b, c, d] && app.win().tabs.active() == Some(d),
                format!("{moved_back:?} active {:?}", app.win().tabs.active()),
            );
            // A drop in the UI arrives as a `move` message on the UI's own IPC channel.
            ui_js(app, &format!("window.ipc.postMessage('move:{a}:3')"));
        }
        71 => {
            let [a, b, c, d] = ["sa", "sb", "sc", "sd"].map(|k| recall(k) as TabId);
            let ids = order(app);
            check("ui-move-command-reorders", ids == [b, c, d, a], format!("{ids:?}"));
            let want = ids_csv(&ids);
            ui_eval(app, "ui-strip-follows-reorder", UI_ORDER_JS, move |r| {
                check("ui-strip-follows-reorder", r == want, format!("{r} want {want}"));
            });
            let icon = app.win().tabs.get(d).and_then(|t| t.favicon.clone()).unwrap_or_default();
            check(
                "favicon-reaches-tab-as-png-data-url",
                icon.starts_with("data:image/png;base64,iVBORw0KGgo"),
                icon.chars().take(60).collect::<String>(),
            );
            let icons: Vec<String> = ids
                .iter()
                .map(|&id| {
                    let f = app.win().tabs.get(id).and_then(|t| t.favicon.clone()).unwrap_or_default();
                    format!("{id}:{}:{}", f.len(), f.chars().skip(22).take(40).collect::<String>())
                })
                .collect();
            check(
                "favicon-only-on-its-tab",
                [a, b, c].iter().all(|&id| app.win().tabs.get(id).is_some_and(|t| t.favicon.is_none())),
                icons.join(" "),
            );
            ui_eval(
                app,
                "favicon-shown-in-ui",
                &format!(
                    "(() => {{ const t = (id) => document.querySelector('[data-id=\"' + id + '\"]'); \
                     const i = t({d}).querySelector('img.icon'); \
                     return [`src=${{i.getAttribute('src').startsWith('data:image/png;base64,')}}`, \
                     `shown=${{i.getBoundingClientRect().width === 16 && i.naturalWidth > 0}}`, \
                     `others=${{[{a}, {b}, {c}].every((id) => !t(id).hasAttribute('data-icon') && !t(id).querySelector('img.icon').hasAttribute('src'))}}`].join(';'); }})()"
                ),
                |r| check("favicon-shown-in-ui", ["src", "shown", "others"].iter().all(|k| field(&r, k) == "true"), &r),
            );
            // Where b (first) and a (last) are, for a real drag of b past a.
            set_spot([f64::NAN; 4]);
            ui_eval(
                app,
                "drag-points-measured",
                &format!(
                    "(() => {{ const r = (id) => document.querySelector('[data-id=\"' + id + '\"]').getBoundingClientRect(); \
                     const b = r({b}), a = r({a}); return `x0=${{b.left + b.width / 2}};y=${{b.top + b.height / 2}};x1=${{a.right - 4}}`; }})()"
                ),
                |r| {
                    set_spot([num(&r, "x0"), num(&r, "y"), num(&r, "x1"), 0.0]);
                    check("drag-points-measured", num(&r, "x1") > num(&r, "x0"), &r);
                },
            );
        }
        72 => {
            let [x0, y, x1, _] = spot();
            if x0.is_finite() && y.is_finite() && x1.is_finite() {
                cdp_drag(&app.win().ui, x0, x1, y);
            }
        }
        73 => {
            let [a, b, c, d] = ["sa", "sb", "sc", "sd"].map(|k| recall(k) as TabId);
            let ids = order(app);
            check("ui-drag-moves-tab", ids == [c, d, a, b], format!("{ids:?}"));
            // Narrow tabs, d inactive (four new blank tabs, the last one
            // active): a drag that starts on d's page icon. (The tab row has
            // the window's full width, so it takes eight tabs at the minimum
            // width to bring them under 52 px, and they still fit.)
            app.win().window.set_inner_size(LogicalSize::new(570.0, 520.0));
            for key in ["se", "sf", "sg", "sh"] {
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
                remember(key, app.win().tabs.active().map_or(-1, |id| id as i64));
            }
            app.flush();
        }
        74 => {
            let [b, d] = ["sb", "sd"].map(|k| recall(k) as TabId);
            check(
                "drag-on-icon-tab-inactive",
                app.win().tabs.active() != Some(d) && app.win().tabs.len() == 8,
                app.win().tabs.to_json(),
            );
            set_spot([f64::NAN; 4]);
            ui_eval(
                app,
                "drag-on-icon-points-measured",
                &format!(
                    "(() => {{ const t = (id) => document.querySelector('[data-id=\"' + id + '\"]'); \
                     const d = t({d}), i = d.querySelector('img.icon').getBoundingClientRect(), b = t({b}).getBoundingClientRect(); \
                     const x = i.left + i.width / 2, y = i.top + i.height / 2, l = document.getElementById('tablist'); \
                     return [`x0=${{x}}`, `y=${{y}}`, `x1=${{b.right - 4}}`, `w=${{d.getBoundingClientRect().width}}`, `iw=${{i.width}}`, \
                     `sel=${{d.getAttribute('aria-selected')}}`, `icon=${{d.hasAttribute('data-icon')}}`, \
                     `on_icon=${{d.querySelector('.fav').contains(document.elementFromPoint(x, y))}}`, \
                     `fits=${{l.scrollWidth <= l.clientWidth}}`,                      `guard=${{(() => {{ const img = d.querySelector('img.icon'); return img.draggable === false && getComputedStyle(img).pointerEvents === 'none'                      && getComputedStyle(d).getPropertyValue('-webkit-user-drag') === 'none'; }})()}}`].join(';'); }})()"
                ),
                |r| {
                    set_spot([num(&r, "x0"), num(&r, "y"), num(&r, "x1"), 0.0]);
                    // Narrow (no title, icon only), inactive, the press point on its icon.
                    check(
                        "drag-on-icon-points-measured",
                        num(&r, "w") < 52.0
                            && num(&r, "iw") == 16.0
                            && field(&r, "sel") == "false"
                            && field(&r, "icon") == "true"
                            && field(&r, "on_icon") == "true"
                            && field(&r, "fits") == "true"
                            && num(&r, "x1") > num(&r, "x0"),
                        &r,
                    );
                    // CDP input never starts a native drag, so the drag below passes
                    // without these guards too; they are checked directly.
                    check("tab-icon-never-starts-native-drag", field(&r, "guard") == "true", &r);
                },
            );
        }
        75 => {
            let [x0, y, x1, _] = spot();
            if x0.is_finite() && y.is_finite() && x1.is_finite() {
                cdp_drag(&app.win().ui, x0, x1, y);
            }
        }
        76 => {
            let [a, b, c, d, e, f, g, h] = ["sa", "sb", "sc", "sd", "se", "sf", "sg", "sh"].map(|k| recall(k) as TabId);
            let ids = order(app);
            check("ui-drag-from-page-icon-moves-tab", ids == [c, a, b, d, e, f, g, h], format!("{ids:?}"));
            // Next: a drag of a to the far left, cancelled with Escape.
            set_spot([f64::NAN; 4]);
            ui_eval(
                app,
                "escape-drag-points-measured",
                &format!(
                    "(() => {{ const r = (id) => document.querySelector('[data-id=\"' + id + '\"]').getBoundingClientRect(); \
                     const a = r({a}), c = r({c}); return `x0=${{a.left + a.width / 2}};y=${{a.top + a.height / 2}};x1=${{c.left + 4}}`; }})()"
                ),
                |r| {
                    set_spot([num(&r, "x0"), num(&r, "y"), num(&r, "x1"), 0.0]);
                    check("escape-drag-points-measured", num(&r, "x1") < num(&r, "x0"), &r);
                },
            );
        }
        77 => {
            let [x0, y, x1, _] = spot();
            if x0.is_finite() && y.is_finite() && x1.is_finite() {
                cdp_drag_hold(&app.win().ui, x0, x1, y);
            }
        }
        78 => {
            // Still held: the tab is being dragged and already shown first.
            let [a, c] = ["sa", "sc"].map(|k| recall(k) as TabId);
            let want = format!("{a},{c},");
            ui_eval(
                app,
                "escape-test-drag-in-progress",
                &format!(
                    "`order=${{{UI_ORDER_JS}}};dragging=${{document.querySelectorAll('[data-dragging]').length}}`"
                ),
                move |r| {
                    check(
                        "escape-test-drag-in-progress",
                        field(&r, "order").starts_with(&want) && field(&r, "dragging") == "1",
                        &r,
                    )
                },
            );
            let [_, y, x1, _] = spot();
            if y.is_finite() && x1.is_finite() {
                cdp_escape_release(&app.win().ui, x1, y);
            }
        }
        79 => {
            let [a, b, c, d, e, f, g, h] = ["sa", "sb", "sc", "sd", "se", "sf", "sg", "sh"].map(|k| recall(k) as TabId);
            let ids = order(app);
            let want = ids_csv(&[c, a, b, d, e, f, g, h]);
            check("escape-cancels-drag", ids == [c, a, b, d, e, f, g, h], format!("{ids:?}"));
            ui_eval(
                app,
                "escape-restores-ui-order",
                &format!(
                    "`order=${{{UI_ORDER_JS}}};dragging=${{document.querySelectorAll('[data-dragging]').length}}`"
                ),
                move |r| {
                    check("escape-restores-ui-order", field(&r, "order") == want && field(&r, "dragging") == "0", &r)
                },
            );
            for id in [e, f, g, h] {
                app.close_tab(id, true);
            }
            app.win().window.set_inner_size(LogicalSize::new(1200.0, 800.0));
            // d's next document declares no icon: the previous one must go.
            if let Some(v) = app.view(d) {
                let _ = v.load_url("https://example.com/?reopen=1&icon=none");
            }
        }
        80 => {
            let d = recall("sd") as TabId;
            check(
                "favicon-dropped-by-next-page",
                tab_url(app, d).contains("icon=none") && app.win().tabs.get(d).is_some_and(|t| t.favicon.is_none()),
                format!(
                    "{} icon {:?}",
                    tab_url(app, d),
                    app.win().tabs.get(d).and_then(|t| t.favicon.as_ref()).map(|f| f.len())
                ),
            );
            ui_eval(
                app,
                "ui-drops-favicon-with-the-page",
                &format!(
                    "(() => {{ const t = document.querySelector('[data-id=\"{d}\"]'); \
                     return `attr=${{t.hasAttribute('data-icon')}};src=${{t.querySelector('img.icon').hasAttribute('src')}}`; }})()"
                ),
                |r| {
                    check(
                        "ui-drops-favicon-with-the-page",
                        field(&r, "attr") == "false" && field(&r, "src") == "false",
                        &r,
                    )
                },
            );
            // Ctrl+Shift+T: close d (a web page) and bring it back in its place.
            app.activate(d);
            let at = app.win().tabs.index_of(d);
            press(app, vk::W, CTRL);
            check(
                "closed-tab-remembered",
                app.win().tabs.get(d).is_none() && app.closed.len() == 1,
                app.win().tabs.to_json(),
            );
            press(app, vk::T, CTRL_SHIFT);
            let back = app.win().tabs.active();
            check(
                "ctrl-shift-t-reopens-in-place",
                back.is_some_and(|id| id != d)
                    && back.and_then(|id| app.win().tabs.index_of(id)) == at
                    && app.win().tabs.len() == 4
                    && app.closed.len() == 0,
                format!(
                    "active {back:?} at {:?} want {at:?}: {}",
                    back.and_then(|id| app.win().tabs.index_of(id)),
                    app.win().tabs.to_json()
                ),
            );
            remember("reopened", back.map_or(-1, |id| id as i64));
            press(app, vk::T, CTRL_SHIFT);
            check(
                "ctrl-shift-t-with-nothing-closed-does-nothing",
                app.win().tabs.len() == 4 && app.win().tabs.active() == back,
                app.win().tabs.to_json(),
            );
        }
        81 => {
            let back = recall("reopened") as TabId;
            check(
                "ctrl-shift-t-tab-is-active",
                app.win().tabs.active() == Some(back),
                format!("{:?} want {back}", app.win().tabs.active()),
            );
            page_eval(app, "ctrl-shift-t-restores-url", "location.href", |r| {
                check("ctrl-shift-t-restores-url", r.starts_with("https://example.com/") && r.contains("reopen=1"), &r);
            });
            remember("opener", back as i64);
            if let Some(v) = app.view(back) {
                let _ = v.load_html(LINKS_HTML);
            }
        }
        82 => {
            remember("len", app.win().tabs.len() as i64);
            // A Ctrl+click, with Ctrl fixed as down for the new-window handler:
            // the thread's key state is shared with WebView2's input queue and
            // goes back to the real state on real input (issue #41). Holding
            // Ctrl for real is on the manual checklist.
            crate::native::override_ctrl(Some(true));
            if let Some(v) = app.view(recall("opener") as TabId) {
                cdp_click_with(v, 100.0, 100.0, "left", 2);
            }
        }
        83 => {
            crate::native::override_ctrl(None);
            let opener = recall("opener") as TabId;
            let bg: Vec<TabId> = order(app).into_iter().filter(|&id| tab_url(app, id).contains("bg=ctrl")).collect();
            check(
                "ctrl-click-opens-background-tab",
                app.win().tabs.len() as i64 == recall("len") + 1
                    && bg.len() == 1
                    && app.win().tabs.active() == Some(opener),
                format!("active {:?} opener {opener}: {}", app.win().tabs.active(), app.win().tabs.to_json()),
            );
            check("background-tab-stays-hidden", only_active_visible(app), "visibility mismatch");
            // Back to the opener if the Ctrl+click took it away, so the middle
            // click below is tested on its own (no-op when it passed).
            app.activate(opener);
            // Middle click. CDP input goes straight to the renderer, so the host
            // window hears of no press: it is told (the WM_PARENTNOTIFY a real
            // press causes) and must have recorded it. A real middle press is on
            // the manual checklist.
            let recorded = app.view(opener).and_then(|v| crate::native::simulate_press(v, true));
            check("simulated-middle-press-recorded-by-host", recorded == Some(true), format!("{recorded:?}"));
            if let Some(v) = app.view(opener) {
                cdp_click_with(v, 100.0, 300.0, "middle", 0);
            }
        }
        84 => {
            let opener = recall("opener") as TabId;
            let mid: Vec<TabId> = order(app).into_iter().filter(|&id| tab_url(app, id).contains("bg=middle")).collect();
            check(
                "middle-click-opens-background-tab",
                app.win().tabs.len() as i64 == recall("len") + 2
                    && mid.len() == 1
                    && app.win().tabs.active() == Some(opener),
                format!("active {:?} opener {opener}: {}", app.win().tabs.active(), app.win().tabs.to_json()),
            );
            // Chromium's windows under a shown and a hidden page, for the log
            // (class:own:path, WS_EX_NOPARENTNOTIFY on the window / on its way
            // to the host). A hidden page's legacy input window is elsewhere.
            let windows = |id: TabId| {
                let probe = app.view(id).map(crate::native::parent_notify_probe).unwrap_or_default();
                probe
                    .iter()
                    .map(|(c, own, path)| format!("{c}:{}{}", u8::from(*own), u8::from(*path)))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let hidden = order(app).into_iter().find(|&id| id != opener && app.win().tabs.active() != Some(id));
            log(&format!("INFO parent-notify shown {}", windows(opener)));
            if let Some(id) = hidden {
                log(&format!("INFO parent-notify hidden {}", windows(id)));
            }
            // The audio test runs on the opener alone (a full-width tab).
            app.activate(opener);
            for id in order(app) {
                if id != opener {
                    app.close_tab(id, true);
                }
            }
            if let Some(v) = app.view(opener) {
                let _ = v.load_html(AUDIO_HTML);
            }
            // Mute first (the tab's sound button), so the test tone is never heard.
            ui_js(app, &format!("document.querySelector('[data-id=\"{opener}\"] .audio').click()"));
        }
        85 => {
            let opener = recall("opener") as TabId;
            // Whether a real press on the shown page reaches the host as
            // WM_PARENTNOTIFY (the middle-click detection): the window the
            // press lands on, whichever Chromium put there, and every window
            // between it and the host must not opt out.
            let target = app.view(opener).and_then(crate::native::press_target_probe);
            check("page-press-notifies-host", target.as_ref().is_some_and(|(_, quiet)| !quiet), format!("{target:?}"));
            if let Some((class, _)) = &target {
                log(&format!("INFO a press on the page lands on {class}"));
            }
            let native_muted = app.view(opener).is_some_and(is_muted);
            check(
                "sound-button-mutes-tab",
                app.win().tabs.get(opener).is_some_and(|t| t.muted) && native_muted,
                format!("native {native_muted}: {}", app.win().tabs.to_json()),
            );
            if let Some(v) = app.view(opener) {
                cdp_click(v, 100.0, 100.0);
            }
        }
        86 => {
            let opener = recall("opener") as TabId;
            page_eval(app, "audio-test-tone-state", "String(window.__tone)", |r| log(&format!("INFO tone {r}")));
            check(
                "audio-indicator-follows-playback",
                app.win().tabs.get(opener).is_some_and(|t| t.audible && t.muted),
                app.win().tabs.to_json(),
            );
            ui_eval(
                app,
                "ui-shows-muted-sound-button",
                &format!(
                    "(() => {{ const t = document.querySelector('[data-id=\"{opener}\"]'), b = t.querySelector('.audio'), \
                     m = getComputedStyle(t.querySelector('.tab-body'), '::after'); \
                     return `audio=${{t.hasAttribute('data-audio')}};muted=${{t.hasAttribute('data-muted')}};w=${{b.getBoundingClientRect().width}};\
                     tw=${{t.getBoundingClientRect().width}};content=${{m.content}};mw=${{parseFloat(m.width) || 0}};label=${{b.getAttribute('aria-label')}}`; }})()"
                ),
                |r| {
                    check(
                        "ui-shows-muted-sound-button",
                        field(&r, "audio") == "true"
                            && field(&r, "muted") == "true"
                            && num(&r, "w") > 0.0
                            && field(&r, "label") == "Unmute tab",
                        &r,
                    );
                    // One sound marker: with the button shown, no corner dot. (`content:
                    // none` = not generated; its declared width is reported regardless.)
                    check(
                        "wide-tab-shows-no-audio-dot",
                        num(&r, "tw") >= 76.0 && num(&r, "w") > 0.0 && field(&r, "content") == "none",
                        &r,
                    );
                },
            );
            // The narrowest strip: 30 tabs at the minimum width, the sound button
            // hidden on every tab. The playing tab must still be marked.
            app.win().window.set_inner_size(LogicalSize::new(MIN_W, 240.0));
            for _ in 0..29 {
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
            }
            app.flush();
        }
        87 => {
            let opener = recall("opener") as TabId;
            let inactive = app.win().tabs.active() != Some(opener) && app.win().tabs.len() == 30;
            check(
                "narrow-audio-test-setup",
                inactive && app.win().tabs.get(opener).is_some_and(|t| t.audible),
                app.win().tabs.to_json(),
            );
            let js = format!(
                "(() => {{ const t = document.querySelector('[data-id=\"{opener}\"]'), m = getComputedStyle(t.querySelector('.tab-body'), '::after'); \
                 return [`w=${{t.getBoundingClientRect().width}}`, `sel=${{t.getAttribute('aria-selected')}}`, \
                 `speaker=${{getComputedStyle(t.querySelector('.audio')).display}}`, `content=${{m.content}}`, `display=${{m.display}}`, \
                 `mw=${{parseFloat(m.width)}}`, `mh=${{parseFloat(m.height)}}`, `bg=${{m.backgroundColor}}`, `bw=${{parseFloat(m.borderTopWidth)}}`, \
                 `title=${{t.title}}`, `label=${{t.getAttribute('aria-label')}}`].join(';'); }})()"
            );
            // Marked: the dot is generated, shown and sized, and the name says so.
            // This tab is muted, so the dot is a ring (clear fill, a border), not
            // the filled dot of a tab that is playing.
            let marked = |r: &str| {
                num(r, "w") < 52.0
                    && field(r, "speaker") == "none"
                    && field(r, "content") != "none"
                    && field(r, "display") != "none"
                    && num(r, "mw") >= 4.0
                    && num(r, "mh") >= 4.0
                    && field(r, "bg").contains("rgba(0, 0, 0, 0)")
                    && num(r, "bw") >= 1.0
                    && field(r, "title").contains("(playing audio, muted)")
                    && field(r, "label").contains("(playing audio, muted)")
            };
            ui_eval(app, "narrow-inactive-tab-shows-audio-mark", &js, move |r| {
                log(&format!("INFO narrow-audio-inactive {r}"));
                check("narrow-inactive-tab-shows-audio-mark", marked(&r) && field(&r, "sel") == "false", &r);
            });
            // The active tab at this width shows only its close button.
            app.activate(opener);
            app.flush();
            ui_eval(app, "narrow-active-tab-shows-audio-mark", &js, move |r| {
                log(&format!("INFO narrow-audio-active {r}"));
                check("narrow-active-tab-shows-audio-mark", marked(&r) && field(&r, "sel") == "true", &r);
            });
            page_js(app, "window.__ctx && window.__ctx.close()");
            close_extra_tabs(app);
            app.win().window.set_inner_size(LogicalSize::new(1200.0, 800.0));
        }
        88 => {
            // Page tools. Find, print and DevTools keys are not ours: they reach
            // WebView2 (find bar, print preview) or nothing (F12, DevTools off).
            use crate::page_tools::keys as pk;
            check(
                "find-print-devtools-keys-reach-webview2",
                Shortcut::from_key(pk::F, CTRL).is_none()
                    && Shortcut::from_key(pk::P, CTRL).is_none()
                    && Shortcut::from_key(pk::F12, NONE).is_none(),
                "Ctrl+F, Ctrl+P or F12 is mapped",
            );
            check(
                "esc-is-the-pages-outside-fullscreen",
                !crate::page_tools::esc_exits_fullscreen(here(app)) && press_live(app, pk::ESCAPE, NONE).is_none(),
                "Esc mapped while not fullscreen",
            );
            let id = app.win().tabs.active().unwrap();
            let content = settings_of(app.view(id).unwrap());
            let ui = settings_of(&app.win().ui);
            log(&format!("INFO settings (devtools, browser keys, zoom): content {content:?}, ui {ui:?}"));
            check("content-keeps-browser-keys", content.1, format!("{content:?}"));
            check("devtools-off-in-ui-and-content", !content.0 && !ui.0, format!("content {content:?} ui {ui:?}"));
            check("zoom-control-on-content-not-ui", content.2 && !ui.2, format!("content {content:?} ui {ui:?}"));
            remember("zoom-a", i64::from(id));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/".into())));
        }
        89 => {
            let a = recall("zoom-a") as TabId;
            check("zoom-test-page-loaded", tab_url(app, a).starts_with("https://example.com/"), tab_url(app, a));
            // A page's Keyboard Lock would take Esc and F11 from the app (and
            // Alt+Tab from the system) in fullscreen; it must not be there.
            page_js(app, KEYBOARD_LOCK_JS);
            let sc = press(app, crate::page_tools::keys::OEM_PLUS, CTRL);
            check("ctrl-plus-is-zoom-in", sc == Some(Shortcut::Page(PageKey::ZoomIn)), format!("{sc:?}"));
        }
        90 => {
            let a = recall("zoom-a") as TabId;
            // The shortcut's handling moves one step (100 -> 110). That a physical
            // key press arrives once (not also as WebView2's own zoom key) is on
            // the manual checklist.
            let native = native_zoom(app, a);
            check(
                "zoom-in-shortcut-moves-one-step",
                app.win().tabs.get(a).is_some_and(|t| t.zoom == 110) && (native - 1.1).abs() < 0.001,
                format!("native {native}: {}", app.win().tabs.to_json()),
            );
            page_eval(app, "zoom-scales-page", "`w=${innerWidth}`", |r| {
                check("zoom-scales-page", (num(&r, "w") - 1200.0 / 1.1).abs() <= 2.0, &r);
            });
            page_eval(app, "keyboard-lock-unavailable", "`main=${window.__kl};iframe=${window.__kl2}`", |r| {
                log(&format!("INFO Keyboard Lock in a content tab: {r}"));
                let main = field(&r, "main");
                check("keyboard-lock-unavailable", main == "missing" || main.starts_with("rejected"), &r);
                let borrowed = field(&r, "iframe");
                check(
                    "keyboard-lock-not-borrowable-from-iframe",
                    borrowed == "missing" || borrowed.starts_with("rejected"),
                    &r,
                );
            });
            ui_eval(app, "zoom-indicator-shows-level", ZOOM_UI_JS, |r| {
                check(
                    "zoom-indicator-shows-level",
                    field(&r, "hidden") == "false"
                        && field(&r, "text") == "110%"
                        && field(&r, "inside") == "true"
                        && field(&r, "top") == "true"
                        && field(&r, "label").contains("110%"),
                    &r,
                );
            });
            // Per tab or per origin: a second tab on the same origin.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
            remember("zoom-b", i64::from(app.win().tabs.active().unwrap()));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?second-tab".into())));
        }
        91 => {
            let (a, b) = (recall("zoom-a") as TabId, recall("zoom-b") as TabId);
            let (za, zb) = (app.win().tabs.get(a).map_or(0, |t| t.zoom), app.win().tabs.get(b).map_or(0, |t| t.zoom));
            let nb = native_zoom(app, b);
            log(&format!(
                "INFO zoom scope: tab A (example.com) {za}%, new tab B on the same origin {zb}% (native {nb}), B url {}",
                tab_url(app, b)
            ));
            check("zoom-state-matches-webview2", zb == crate::page_tools::zoom_percent(nb), format!("{zb} vs {nb}"));
            let want = if zb == 100 { "hidden=true".to_string() } else { format!("text={zb}%") };
            ui_eval(app, "zoom-indicator-follows-new-tab", ZOOM_UI_JS, move |r| {
                check("zoom-indicator-follows-new-tab", r.contains(&want), format!("want {want}: {r}"));
            });
            app.activate(a);
            app.flush();
            ui_eval(app, "zoom-indicator-follows-tab-switch", ZOOM_UI_JS, |r| {
                check(
                    "zoom-indicator-follows-tab-switch",
                    field(&r, "hidden") == "false" && field(&r, "text") == "110%",
                    &r,
                );
            });
            // Does a zoom set by the host survive a navigation to another origin?
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.org/".into())));
        }
        92 => {
            let a = recall("zoom-a") as TabId;
            let za = app.win().tabs.get(a).map_or(0, |t| t.zoom);
            let na = native_zoom(app, a);
            log(&format!("INFO zoom scope: tab A after navigating to {} is at {za}% (native {na})", tab_url(app, a)));
            check(
                "zoom-state-matches-webview2-after-navigation",
                tab_url(app, a).starts_with("https://example.org/") && za == crate::page_tools::zoom_percent(na),
                format!("{za} vs {na} at {}", tab_url(app, a)),
            );
            let sc = press(app, crate::page_tools::keys::ZERO, CTRL);
            check("ctrl-0-is-zoom-reset", sc == Some(Shortcut::Page(PageKey::ZoomReset)), format!("{sc:?}"));
        }
        93 => {
            let a = recall("zoom-a") as TabId;
            let na = native_zoom(app, a);
            check(
                "ctrl-0-resets-zoom",
                app.win().tabs.get(a).is_some_and(|t| t.zoom == 100) && (na - 1.0).abs() < 0.001,
                format!("native {na}: {}", app.win().tabs.to_json()),
            );
            ui_eval(app, "zoom-indicator-hidden-at-100", ZOOM_UI_JS, |r| {
                check("zoom-indicator-hidden-at-100", field(&r, "hidden") == "true" && num(&r, "w") == 0.0, &r);
            });
            let sc = press(app, crate::page_tools::keys::SUBTRACT, CTRL);
            check("ctrl-numpad-minus-is-zoom-out", sc == Some(Shortcut::Page(PageKey::ZoomOut)), format!("{sc:?}"));
        }
        94 => {
            let a = recall("zoom-a") as TabId;
            let na = native_zoom(app, a);
            check(
                "zoom-out-one-step",
                app.win().tabs.get(a).is_some_and(|t| t.zoom == 90) && (na - 0.9).abs() < 0.001,
                format!("native {na}: {}", app.win().tabs.to_json()),
            );
            ui_eval(app, "zoom-indicator-shows-zoom-out", ZOOM_UI_JS, |r| {
                check(
                    "zoom-indicator-shows-zoom-out",
                    field(&r, "hidden") == "false" && field(&r, "text") == "90%",
                    &r,
                );
            });
            // The indicator is the reset button (click -> IPC zoom-reset:<id>).
            ui_js(app, "document.getElementById('zoom').click()");
        }
        95 => {
            let a = recall("zoom-a") as TabId;
            let na = native_zoom(app, a);
            check(
                "zoom-indicator-click-resets",
                app.win().tabs.get(a).is_some_and(|t| t.zoom == 100) && (na - 1.0).abs() < 0.001,
                format!("native {na}: {}", app.win().tabs.to_json()),
            );
            ui_eval(app, "zoom-indicator-hidden-after-reset", ZOOM_UI_JS, |r| {
                check("zoom-indicator-hidden-after-reset", field(&r, "hidden") == "true", &r);
            });
            // Tab B has served its purpose (zoom scope); later steps count on two tabs.
            app.close_tab(recall("zoom-b") as TabId, true);
            // Ctrl+wheel is WebView2's own; whether a CDP wheel reaches it is only noted.
            if let Some(v) = app.view(a) {
                cdp(
                    v,
                    "Input.dispatchMouseEvent",
                    r#"{"type":"mouseWheel","x":300,"y":300,"deltaX":0,"deltaY":-120,"modifiers":2}"#,
                );
            }
        }
        96 => {
            let a = recall("zoom-a") as TabId;
            log(&format!(
                "INFO CDP Ctrl+wheel up: tab A at {}% (native {})",
                app.win().tabs.get(a).map_or(0, |t| t.zoom),
                native_zoom(app, a)
            ));
            press(app, crate::page_tools::keys::ZERO, CTRL);
            // F11 from a normal 1200x800 window.
            if let Ok(p) = app.win().window.outer_position() {
                remember("win-x", i64::from(p.x));
                remember("win-y", i64::from(p.y));
            }
            let sc = press(app, crate::page_tools::keys::F11, NONE);
            check("f11-is-toggle-fullscreen", sc == Some(Shortcut::Page(PageKey::ToggleFullscreen)), format!("{sc:?}"));
            // The strip gives way to the notice band (checked in the next step).
            check(
                "f11-hides-strip",
                app.win().fullscreen.window
                    && app.win().window.fullscreen().is_some()
                    && app.win().fullscreen.notice_up(),
                format!("{:?} ui visible {}", app.win().fullscreen, visible(&app.win().ui)),
            );
            // State only: the Esc mapping is armed (a real Esc key is on the manual list).
            check("esc-mapping-armed-in-f11", crate::page_tools::esc_exits_fullscreen(here(app)), "Esc not armed");
        }
        97 => {
            check_layout("f11-covers-screen", fullscreen_layout(app));
            page_eval(
                app,
                "f11-page-gets-whole-screen",
                "`w=${innerWidth};h=${innerHeight};sw=${screen.width};sh=${screen.height}`",
                |r| {
                    check(
                        "f11-page-gets-whole-screen",
                        (num(&r, "w") - num(&r, "sw")).abs() <= 1.0 && (num(&r, "h") - num(&r, "sh")).abs() <= 1.0,
                        &r,
                    );
                },
            );
            check_notice(
                app,
                ["f11-notice-over-page", "f11-notice-shows", "f11-notice-keeps-page-focus"],
                "",
                F11_NOTICE,
            );
            capture(app, "16-fullscreen-f11");
        }
        98 => {
            // NOTICE_TIME (3.5 s) after F11: the notice is gone, the strip stays hidden.
            check(
                "f11-notice-times-out",
                !app.win().fullscreen.notice_up() && !visible(&app.win().ui) && app.win().fullscreen.window,
                format!("{:?} ui visible {}", app.win().fullscreen, visible(&app.win().ui)),
            );
            ui_eval(app, "f11-notice-hidden-after-timeout", NOTICE_UI_JS, |r| {
                check(
                    "f11-notice-hidden-after-timeout",
                    field(&r, "hidden") == "true" && field(&r, "inert") == "false",
                    &r,
                );
            });
            check_layout("f11-covers-screen-after-notice", fullscreen_layout(app));
            // The mapping with the live Esc state, then the app's handling of it.
            let sc = press_live(app, crate::page_tools::keys::ESCAPE, NONE);
            check("esc-mapping-leaves-f11", sc == Some(Shortcut::Page(PageKey::ExitFullscreen)), format!("{sc:?}"));
        }
        99 => {
            check_layout("esc-restores-window", normal_layout(app, false));
            let p = app.win().window.outer_position().map(|p| (i64::from(p.x), i64::from(p.y))).unwrap_or((-1, -1));
            check(
                "f11-restores-position",
                p == (recall("win-x"), recall("win-y")),
                format!("{p:?} want {}, {}", recall("win-x"), recall("win-y")),
            );
            check(
                "esc-disarmed-after-fullscreen",
                !crate::page_tools::esc_exits_fullscreen(here(app))
                    && press_live(app, crate::page_tools::keys::ESCAPE, NONE).is_none(),
                "Esc still mapped",
            );
            app.win().window.set_maximized(true);
        }
        100 => {
            check("maximized-before-f11", app.win().window.is_maximized(), "not maximized");
            press(app, crate::page_tools::keys::F11, NONE);
        }
        101 => {
            check_layout("f11-from-maximized-covers-screen", fullscreen_layout(app));
            // Every entry shows the notice again.
            check(
                "f11-notice-again-on-reentry",
                app.win().fullscreen.notice_up() && visible(&app.win().ui),
                format!("{:?}", app.win().fullscreen),
            );
            ui_eval(app, "f11-notice-text-on-reentry", NOTICE_UI_JS, |r| {
                check(
                    "f11-notice-text-on-reentry",
                    field(&r, "hidden") == "false" && field(&r, "text") == F11_NOTICE,
                    &r,
                );
            });
            press(app, crate::page_tools::keys::F11, NONE);
        }
        102 => {
            check_layout("f11-again-restores-maximized", normal_layout(app, true));
            app.win().window.set_maximized(false);
            // The requestFullscreen page, on a real origin (the notice names it).
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?fullscreen".into())));
        }
        103 => {
            check_layout("unmaximized-after-fullscreen", normal_layout(app, false));
            write_fullscreen_page(app);
        }
        104 => {
            // A trusted click on the page's requestFullscreen button.
            if let Some(v) = app.view(recall("zoom-a") as TabId) {
                cdp_click(v, 150.0, 100.0);
            }
        }
        105 => {
            let a = recall("zoom-a") as TabId;
            check(
                "page-fullscreen-reported",
                app.win().fullscreen.page == Some(a) && !app.win().fullscreen.window,
                format!("{:?}", app.win().fullscreen),
            );
            check_layout("page-fullscreen-covers-screen", fullscreen_layout(app));
            // (Asked without a gesture: what the page has when it leaves full
            // screen, below, is not the test's.)
            quiet_page_eval(app, "page-fullscreen-element-fills-screen", FS_PAGE_JS, |r| {
                check(
                    "page-fullscreen-element-fills-screen",
                    field(&r, "fs") == "stage"
                        && (num(&r, "ew") - num(&r, "sw")).abs() <= 1.0
                        && (num(&r, "eh") - num(&r, "sh")).abs() <= 1.0,
                    &r,
                );
            });
            check_notice(
                app,
                ["page-notice-over-page", "page-notice-names-site", "page-notice-keeps-page-focus"],
                "example.com",
                PAGE_NOTICE,
            );
            check(
                "esc-mapping-armed-in-page-fullscreen",
                crate::page_tools::esc_exits_fullscreen(here(app)),
                "Esc left to the page",
            );
            capture(app, "17-fullscreen-page");
            remember("fs-tabs", app.win().tabs.len() as i64);
            // Esc through the host: it restores the window whatever the page does.
            let sc = press_live(app, crate::page_tools::keys::ESCAPE, NONE);
            check(
                "esc-mapping-leaves-page-fullscreen",
                sc == Some(Shortcut::Page(PageKey::ExitFullscreen)),
                format!("{sc:?}"),
            );
        }
        106 => {
            check_layout("page-fullscreen-exit-restores-window", normal_layout(app, false));
            check(
                "page-fullscreen-state-cleared",
                !app.win().fullscreen.on() && !app.win().fullscreen.notice_up(),
                format!("{:?}", app.win().fullscreen),
            );
            // The page tried a pop-up as it left: Taser's own request to leave
            // must not count as the user's click.
            let title = app.win().tabs.get(recall("zoom-a") as TabId).map(|t| t.title.clone()).unwrap_or_default();
            let (tabs, before) = (app.win().tabs.len() as i64, recall("fs-tabs"));
            check(
                "leaving-page-fullscreen-lends-no-gesture",
                title == "Left, no gesture, refused" && tabs == before,
                format!("title {title:?}, {tabs} tabs, {before} before"),
            );
            page_eval(app, "page-left-fullscreen", "`fs=${document.fullscreenElement}`", |r| {
                check("page-left-fullscreen", field(&r, "fs") == "null", &r);
            });
            ui_eval(app, "notice-gone-strip-back", NOTICE_UI_JS, |r| {
                check("notice-gone-strip-back", field(&r, "hidden") == "true" && field(&r, "inert") == "false", &r);
            });
            // A second tab to switch to while the page is fullscreen.
            let a = recall("zoom-a") as TabId;
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
            remember("fs-other", i64::from(app.win().tabs.active().unwrap()));
            app.activate(a);
            app.flush();
            // A fresh document for the second request.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?fullscreen-2".into())));
        }
        107 => write_fullscreen_page(app),
        108 => {
            if let Some(v) = app.view(recall("zoom-a") as TabId) {
                cdp_click(v, 150.0, 100.0);
            }
        }
        109 => {
            let a = recall("zoom-a") as TabId;
            let other = recall("fs-other") as TabId;
            log(&format!(
                "INFO second fullscreen request: {:?}, active {:?}, tabs {}",
                app.win().fullscreen,
                app.win().tabs.active(),
                app.win().tabs.len()
            ));
            page_eval(
                app,
                "second-fullscreen-request-state",
                "`req=${window.__fs};fs=${document.fullscreenElement && document.fullscreenElement.id};vis=${document.visibilityState};focus=${document.hasFocus()}`",
                |r| {
                    log(&format!("INFO second fullscreen request in page: {r}"));
                },
            );
            check("page-fullscreen-again", app.win().fullscreen.page == Some(a), format!("{:?}", app.win().fullscreen));
            check_layout("page-fullscreen-again-covers-screen", fullscreen_layout(app));
            check(
                "page-notice-again-on-reentry",
                app.win().fullscreen.notice_up() && visible(&app.win().ui),
                format!("{:?}", app.win().fullscreen),
            );
            ui_eval(app, "page-notice-site-on-reentry", NOTICE_UI_JS, |r| {
                check(
                    "page-notice-site-on-reentry",
                    field(&r, "hidden") == "false" && field(&r, "site") == "example.com",
                    &r,
                );
            });
            // Another tab's renderer failing leaves this tab's fullscreen alone.
            app.handle(UserEvent::ProcessFailed {
                origin: Origin::Tab(other),
                failure: crate::app::Failure::RendererExited,
            });
            check(
                "other-tab-failure-keeps-fullscreen",
                app.win().fullscreen.page == Some(a),
                format!("{:?}", app.win().fullscreen),
            );
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NextTab));
            check(
                "tab-switch-ends-page-fullscreen",
                app.win().tabs.active() == Some(other)
                    && !app.win().fullscreen.on()
                    && !app.win().fullscreen.notice_up()
                    && visible(&app.win().ui),
                format!("{:?} ui visible {}", app.win().fullscreen, visible(&app.win().ui)),
            );
        }
        110 => {
            let a = recall("zoom-a") as TabId;
            check_layout("tab-switch-restores-window", normal_layout(app, false));
            check("tab-switch-shows-only-new-tab", only_active_visible(app), "views out of step");
            eval(app.view(a), "old-tab-left-element-fullscreen", "`fs=${document.fullscreenElement}`", |r| {
                check("old-tab-left-element-fullscreen", field(&r, "fs") == "null", &r);
            });
            // A third entry, for a renderer failure of the fullscreen tab itself.
            app.activate(a);
            app.flush();
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?fullscreen-3".into())));
        }
        111 => write_fullscreen_page(app),
        112 => {
            if let Some(v) = app.view(recall("zoom-a") as TabId) {
                cdp_click(v, 150.0, 100.0);
            }
        }
        113 => {
            let a = recall("zoom-a") as TabId;
            check(
                "page-fullscreen-third",
                app.win().fullscreen.page == Some(a) && app.win().fullscreen.notice_up(),
                format!("{:?}", app.win().fullscreen),
            );
            // The event WebView2 raises when this tab's renderer dies.
            app.handle(UserEvent::ProcessFailed {
                origin: Origin::Tab(a),
                failure: crate::app::Failure::RendererExited,
            });
            check(
                "failed-tab-gives-up-fullscreen",
                !app.win().fullscreen.on()
                    && !app.win().fullscreen.notice_up()
                    && visible(&app.win().ui)
                    && !crate::page_tools::esc_exits_fullscreen(here(app)),
                format!("{:?} ui visible {}", app.win().fullscreen, visible(&app.win().ui)),
            );
        }
        114 => {
            check_layout("failed-tab-restores-window", normal_layout(app, false));
            // F11 belongs to the window: it stays across a tab switch.
            press(app, crate::page_tools::keys::F11, NONE);
        }
        115 => {
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NextTab));
            check(
                "f11-survives-tab-switch",
                app.win().tabs.active() == Some(recall("fs-other") as TabId) && app.win().fullscreen.window,
                format!("{:?}", app.win().fullscreen),
            );
            check_layout("f11-switched-tab-covers-screen", fullscreen_layout(app));
            // The notice (still up) stays above the newly shown page.
            check_layout("notice-above-switched-tab", notice_on_top(app));
            press(app, crate::page_tools::keys::F11, NONE);
        }
        116 => {
            check_layout("f11-off-after-tab-switch", normal_layout(app, false));
            press(app, crate::page_tools::keys::F11, NONE);
        }
        117 => {
            // Ctrl+L needs the strip: fullscreen gives way.
            let sc = press(app, vk::L, CTRL);
            check(
                "ctrl-l-leaves-fullscreen",
                sc == Some(Shortcut::FocusAddress) && !app.win().fullscreen.on(),
                format!("{sc:?} {:?}", app.win().fullscreen),
            );
        }
        118 => {
            check_layout("ctrl-l-restores-window", normal_layout(app, false));
            ui_eval(
                app,
                "ctrl-l-focuses-address-after-fullscreen",
                "`focus=${document.hasFocus()};el=${document.activeElement && document.activeElement.id}`",
                |r| {
                    check(
                        "ctrl-l-focuses-address-after-fullscreen",
                        field(&r, "focus") == "true" && field(&r, "el") == "address",
                        &r,
                    );
                },
            );
        }
        119 => {
            press(app, crate::page_tools::keys::F11, NONE);
            remember("tabs-before-ctrl-t", app.win().tabs.len() as i64);
        }
        120 => {
            // Ctrl+T: a new tab whose address bar must be usable.
            let sc = press(app, vk::T, CTRL);
            check(
                "ctrl-t-leaves-fullscreen",
                sc == Some(Shortcut::NewTab)
                    && !app.win().fullscreen.on()
                    && app.win().tabs.len() as i64 == recall("tabs-before-ctrl-t") + 1,
                format!("{sc:?} {:?}, {} tabs", app.win().fullscreen, app.win().tabs.len()),
            );
        }
        121 => {
            check_layout("ctrl-t-restores-window", normal_layout(app, false));
            ui_eval(
                app,
                "ctrl-t-focuses-address-after-fullscreen",
                "`focus=${document.hasFocus()};el=${document.activeElement && document.activeElement.id}`",
                |r| {
                    check(
                        "ctrl-t-focuses-address-after-fullscreen",
                        field(&r, "focus") == "true" && field(&r, "el") == "address",
                        &r,
                    );
                },
            );
            if let Some(id) = app.win().tabs.active() {
                app.close_tab(id, false);
            }
            app.activate(recall("zoom-a") as TabId);
        }
        122 => {
            // N1: a click on the notice band takes the keyboard into the UI
            // webview; the timeout must hand it back to the page.
            press(app, crate::page_tools::keys::F11, NONE);
        }
        123 => {
            // In-app stand-in for that click: focus moved into the UI webview
            // through its controller (no desktop input).
            let _ = app.win().ui.focus();
            ui_eval(
                app,
                "notice-band-focus-moves-to-ui",
                "`up=${!document.getElementById('fs-notice').hidden};focus=${document.hasFocus()}`",
                |r| {
                    check(
                        "notice-band-focus-moves-to-ui",
                        field(&r, "up") == "true" && field(&r, "focus") == "true",
                        &r,
                    );
                },
            );
        }
        124 => {
            check(
                "notice-timeout-hides-band",
                app.win().fullscreen.window && !app.win().fullscreen.notice_up() && !visible(&app.win().ui),
                format!("{:?} ui visible {}", app.win().fullscreen, visible(&app.win().ui)),
            );
            page_eval(app, "notice-timeout-gives-page-keys-back", "`focus=${document.hasFocus()}`", |r| {
                check("notice-timeout-gives-page-keys-back", field(&r, "focus") == "true", &r);
            });
        }
        125 => {
            press(app, crate::page_tools::keys::F11, NONE);
            check("f11-off-before-stale-timer", !app.win().fullscreen.on(), format!("{:?}", app.win().fullscreen));
        }
        126 => {
            // N2: F11 on, off and on again within about 1 s; the first entry's
            // timer must not take the second entry's notice down.
            press(app, crate::page_tools::keys::F11, NONE);
        }
        127 => {
            press(app, crate::page_tools::keys::F11, NONE);
        }
        128 => {
            press(app, crate::page_tools::keys::F11, NONE);
        }
        129 => {
            // About 4 s after the first entry (its deadline passed), 3 s after
            // the second.
            check(
                "stale-notice-timer-ignored",
                app.win().fullscreen.window && app.win().fullscreen.notice_up() && visible(&app.win().ui),
                format!("{:?} ui visible {}", app.win().fullscreen, visible(&app.win().ui)),
            );
        }
        130 => {
            // Past the second entry's deadline.
            check(
                "notice-times-out-after-reentry",
                app.win().fullscreen.window && !app.win().fullscreen.notice_up() && !visible(&app.win().ui),
                format!("{:?} ui visible {}", app.win().fullscreen, visible(&app.win().ui)),
            );
            press(app, crate::page_tools::keys::F11, NONE);
        }
        131 => {
            // The find bar, opened in-app through WebView2's Find API (the same bar
            // Ctrl+F opens): a window of the browser process, outside our HWND tree.
            BASE_WINDOWS.set(browser_windows(app).into_iter().map(|(h, _)| h).collect());
            log(&format!("INFO browser-process windows before find: {:?}", browser_windows(app)));
            let started = app.view(recall("zoom-a") as TabId).map(|v| {
                // Ctrl+F comes from a focused page.
                let _ = v.focus();
                find_start(v, "needle")
            });
            match started {
                Some(Ok(f)) => FIND.with(|c| *c.borrow_mut() = Some(f)),
                other => check("find-api-starts", false, format!("{other:?}")),
            }
        }
        132 => {
            let hr = FIND_START.load(Ordering::Relaxed);
            let count = FIND.with(|c| {
                c.borrow().as_ref().map_or(-1, |f| {
                    let mut n = -1;
                    unsafe {
                        let _ = f.MatchCount(&mut n);
                    }
                    n
                })
            });
            check("find-api-starts", hr == 0, format!("Start completed with {hr:#x}"));
            check("find-counts-matches", count == 3, format!("{count} matches"));
            let bar = find_bar(app);
            log(&format!(
                "INFO find bar windows: {bar:?}; app window at {:?} size {:?}",
                app.win().window.outer_position(),
                app.win().window.outer_size()
            ));
            check("find-bar-opens", !bar.is_empty(), "no new browser-process window");
            if let Some((_, r)) = bar.first() {
                remember("bar-x", i64::from(r[0]));
                remember("bar-y", i64::from(r[1]));
            }
            capture(app, "18-find");
            // Window move: does the bar follow?
            if let Ok(p) = app.win().window.outer_position() {
                app.win().window.set_outer_position(tao::dpi::PhysicalPosition::new(p.x + 80, p.y + 50));
            }
        }
        133 => {
            let bar = find_bar(app);
            let moved =
                bar.first().map(|(_, r)| (i64::from(r[0]) - recall("bar-x"), i64::from(r[1]) - recall("bar-y")));
            log(&format!(
                "INFO find bar after the window moved by (80, 50) px to {:?}: {bar:?}, bar moved by {moved:?}",
                app.win().window.outer_position()
            ));
            app.win()
                .window
                .set_outer_position(tao::dpi::PhysicalPosition::new(recall("win-x") as i32, recall("win-y") as i32));
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NextTab));
        }
        134 => {
            let bar = find_bar(app);
            log(&format!("INFO find bar after switching to another tab: {bar:?}"));
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NextTab));
        }
        135 => {
            let bar = find_bar(app);
            log(&format!("INFO find bar after switching back to the searched tab: {bar:?}"));
            FIND.with(|c| {
                if let Some(f) = c.borrow_mut().take() {
                    unsafe {
                        let _ = f.Stop();
                    }
                }
            });
        }
        136 => {
            let bar = find_bar(app);
            check("find-stop-closes-bar", bar.is_empty(), format!("{bar:?}"));
            close_extra_tabs(app);
            app.win().window.set_inner_size(LogicalSize::new(1200.0, 800.0));
        }
        137 => {
            // Session + window place: saved, readable, matching the app.
            crate::session::save(app);
            check("store-flushes", crate::store::flush(Duration::from_secs(2)), "writer did not finish in 2 s");
            let (session_path, window_path) = app.persist.paths().unwrap_or_default();
            let read = |p: &std::path::Path| {
                std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            };
            let want: Vec<String> =
                crate::session::Session::capture(&app.win().tabs).tabs.into_iter().map(|t| t.url).collect();
            let s = read(&session_path).unwrap_or_default();
            let got: Vec<String> = s["tabs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t["url"].as_str().map(str::to_string))
                .collect();
            check(
                "session-file-saved",
                s["v"] == 1 && !want.is_empty() && got == want,
                format!("{}: {s} (want tabs {want:?})", session_path.display()),
            );
            let w = read(&window_path).unwrap_or_default();
            let (pos, size) = (app.win().window.outer_position().unwrap_or_default(), app.win().window.inner_size());
            check(
                "window-file-saved",
                w["v"] == 1
                    && w["x"] == pos.x
                    && w["y"] == pos.y
                    && w["width"] == size.width
                    && w["height"] == size.height
                    && w["maximized"] == false,
                format!("{}: {w} (window at {pos:?}, inner {size:?})", window_path.display()),
            );
            remember("tabs-before-ipc", app.win().tabs.len() as i64);
            let r = send_ipc(crate::instance::OPEN, &utf16("https://example.com/?ipc=1"));
            check("ipc-accepts-web-url", r == Some(1), format!("{r:?}"));
            // A late copy of the same message (the sender timed out and
            // retried) is taken but must not open a second tab (step 138).
            let r = send_ipc(crate::instance::OPEN, &utf16("https://example.com/?ipc=1"));
            check("ipc-accepts-repeat", r == Some(1), format!("{r:?}"));
        }
        138 => {
            let before = recall("tabs-before-ipc");
            check(
                "ipc-url-opens-new-active-tab",
                app.win().tabs.len() as i64 == before + 1 && active_url(app).starts_with("https://example.com/?ipc=1"),
                format!("{} tabs (were {before}), active {}", app.win().tabs.len(), active_url(app)),
            );
            let ipc_tabs = app
                .win()
                .tabs
                .ids()
                .filter(|id| app.win().tabs.get(*id).is_some_and(|t| t.url.contains("ipc=1")))
                .count();
            check("ipc-repeat-opens-once", ipc_tabs == 1, format!("{ipc_tabs} tabs with the address"));
            remember("tabs-before-ipc", app.win().tabs.len() as i64);
            app.win().window.set_minimized(true);
            let r = send_ipc(crate::instance::OPEN, &[]);
            check("ipc-accepts-empty-payload", r == Some(1), format!("{r:?}"));
        }
        139 => {
            let before = recall("tabs-before-ipc");
            check(
                "ipc-empty-payload-shows-window",
                !app.win().window.is_minimized()
                    && app.win().window.is_visible()
                    && app.win().tabs.len() as i64 == before,
                format!(
                    "minimized {}, visible {}, {} tabs (were {before})",
                    app.win().window.is_minimized(),
                    app.win().window.is_visible(),
                    app.win().tabs.len()
                ),
            );
            let open = crate::instance::OPEN;
            let url = utf16("https://example.com/?ipc=bad");
            let cases: [(&'static str, usize, Vec<u8>); 8] = [
                ("ipc-rejects-odd-length", open, url[..3].to_vec()),
                ("ipc-rejects-oversize", open, vec![b'a'; crate::instance::MAX_PAYLOAD + 2]),
                ("ipc-rejects-nul", open, utf16("https://example.com/\0?ipc=bad")),
                ("ipc-rejects-invalid-utf16", open, vec![0x00, 0xD8, b'a', 0]),
                ("ipc-rejects-unknown-kind", crate::instance::PROBE + 1, url.clone()),
                ("ipc-rejects-probe", crate::instance::PROBE, Vec::new()),
                ("ipc-rejects-javascript", open, utf16("javascript:alert(1)")),
                ("ipc-rejects-file", open, utf16("file:///C:/Windows/win.ini")),
            ];
            for (name, kind, bytes) in cases {
                let r = send_ipc(kind, &bytes);
                check(name, r == Some(0), format!("{r:?}"));
            }
            // Once the app is exiting, even a valid address is refused (the
            // sender retries and then starts itself).
            crate::instance::set_quitting(true);
            let r = send_ipc(open, &utf16("https://example.com/?ipc=quitting"));
            crate::instance::set_quitting(false);
            check("ipc-refused-while-quitting", r == Some(0), format!("{r:?}"));
            // A second start finds our IPC window as genuine Taser, and
            // uses no window whose process fails the check.
            let (trusted, unverified) =
                crate::store::data_dir().map(|d| crate::instance::probe_find(&d)).unwrap_or_default();
            check("ipc-own-window-verified", trusted == Some(std::process::id()), format!("{trusted:?}"));
            check("ipc-unverified-window-skipped", unverified.is_none(), format!("{unverified:?}"));
            // The UIPI probe a normal start sends an elevated Taser's
            // window gets through to one at our own level.
            let blocked = crate::store::data_dir().and_then(|d| crate::instance::probe_blocks_self(&d));
            check("ipc-probe-reaches-own-level", blocked == Some(false), format!("{blocked:?}"));
        }
        140 => {
            let before = recall("tabs-before-ipc");
            check(
                "ipc-rejects-open-nothing",
                app.win().tabs.len() as i64 == before,
                format!("{} tabs (were {before})", app.win().tabs.len()),
            );
            // The IPC tab (step 138) was never saved explicitly: the debounce did it.
            let (session_path, _) = app.persist.paths().unwrap_or_default();
            let saved = std::fs::read_to_string(&session_path).unwrap_or_default();
            check("session-saves-itself-after-changes", saved.contains("ipc=1"), &saved);

            // A session file as a crash (or another hand) could leave it.
            let src = dir().join("restore-src");
            let r = |i: u32| format!("https://example.com/?r={i}");
            let file = serde_json::json!({
                "v": 1,
                "active": 2,
                "tabs": [
                    { "url": r(0), "title": "Saved R0", "zoom": 100 },
                    { "url": "javascript:alert(1)", "title": "script" },
                    { "url": r(1), "title": "Saved R1", "zoom": 150 },
                    { "url": "file:///C:/Windows/win.ini", "title": "file" },
                    { "url": r(2), "title": format!("Saved R2 {}", "x".repeat(600)), "zoom": 9000 },
                    { "url": format!("https://example.com/?{}", "a".repeat(9000)), "title": "oversize" },
                    { "url": "about:blank", "title": "blank" },
                ],
            });
            let _ = std::fs::create_dir_all(&src);
            let _ = std::fs::write(src.join("session.json"), file.to_string());
            let loaded = crate::store::Store::<crate::session::Session>::new(&src).load();
            let s = loaded.value;
            let urls: Vec<&str> = s.tabs.iter().map(|t| t.url.as_str()).collect();
            check(
                "restore-file-filtered",
                loaded.source == crate::store::Source::File
                    && urls == [r(0), r(1), r(2)]
                    && s.active == 1
                    && s.tabs[1].zoom == 150
                    // 9000 is no zoom: the tab will have the default one.
                    && s.tabs[2].zoom == 0
                    && s.tabs[2].title.chars().count() == crate::session::MAX_TITLE,
                format!("{:?} {urls:?} active {}", loaded.source, s.active),
            );
            let old: Vec<TabId> = app.win().tabs.ids().collect();
            let active = crate::session::restore(app, &s);
            for id in old {
                app.close_tab(id, false);
            }
            let ids: Vec<TabId> = app.win().tabs.ids().collect();
            let got: Vec<String> = ids.iter().map(|&id| tab_url(app, id)).collect();
            check(
                "restore-order-and-active",
                got == [r(0), r(1), r(2)]
                    && active.is_some()
                    && app.win().tabs.active() == active
                    && active == ids.get(1).copied(),
                format!("{got:?}, active {:?} of {ids:?}", app.win().tabs.active()),
            );
            let with_view: Vec<TabId> = app.win().views.iter().map(|(id, _)| *id).collect();
            check(
                "restore-only-active-gets-view",
                active.is_some() && with_view == [active.unwrap()],
                format!("views {with_view:?}, tabs {ids:?}"),
            );
            for (i, id) in ids.iter().enumerate().take(3) {
                remember(["restored-0", "restored-1", "restored-2"][i], i64::from(*id));
            }
        }
        141 => {
            let ids = [recall("restored-0"), recall("restored-1"), recall("restored-2")].map(|v| v as TabId);
            let r1 = app.win().tabs.get(ids[1]);
            check(
                "restored-active-tab-loads",
                r1.is_some_and(|t| t.url.starts_with("https://example.com/?r=1") && !t.loading),
                format!("{r1:?}"),
            );
            let z = native_zoom(app, ids[1]);
            check("restored-zoom-applied", (z - 1.5).abs() < 0.01, format!("native zoom {z}"));
            ui_eval(
                app,
                "restored-lazy-tabs-show-titles",
                "[...document.querySelectorAll('#tablist [role=tab] .title')].map(e => e.textContent).join('|')",
                |r| {
                    let t: Vec<&str> = r.split('|').collect();
                    check(
                        "restored-lazy-tabs-show-titles",
                        t.len() == 3 && t[0] == "Saved R0" && t[2].starts_with("Saved R2 xxx"),
                        format!("{:?}", r.chars().take(120).collect::<String>()),
                    );
                },
            );
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NextTab));
            check(
                "lazy-tab-gets-view-on-activate",
                app.win().tabs.active() == Some(ids[2]) && app.view(ids[2]).is_some() && app.win().views.len() == 2,
                format!(
                    "active {:?}, views {:?}",
                    app.win().tabs.active(),
                    app.win().views.iter().map(|(id, _)| *id).collect::<Vec<_>>()
                ),
            );
        }
        142 => {
            let id = recall("restored-2") as TabId;
            let t = app.win().tabs.get(id);
            check(
                "lazy-tab-loads-on-activate",
                t.is_some_and(|t| t.url.starts_with("https://example.com/?r=2") && !t.loading)
                    && only_active_visible(app),
                format!("{t:?}"),
            );
            capture(app, "19-restored");
            // A tab whose webview is gone (as when it could not be made)
            // gets one again from reload, and from navigate.
            if let Some(id) = app.win().tabs.active() {
                drop_view(app, id);
                app.handle(UserEvent::Shortcut(here(app), Shortcut::Reload));
                let revived = app.view(id).is_some_and(visible);
                check("reload-recreates-missing-view", revived, "no visible webview after reload");
                drop_view(app, id);
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?revived=1".into())));
                let revived = app.view(id).is_some_and(visible);
                check(
                    "navigate-recreates-missing-view",
                    revived && active_url(app).contains("revived=1"),
                    format!("visible {revived}, active {}", active_url(app)),
                );
            }
            close_extra_tabs(app);
        }
        143 => {
            // A real second start: this same build, same self-test profile,
            // with an address. It must hand over and exit, never run.
            remember("tabs-before-child", app.win().tabs.len() as i64);
            remember("windows-before-child", windows_of(std::process::id()).len() as i64);
            let spawned = spawn_second_start("https://example.com/?second=1");
            check("second-start-spawned", spawned.is_ok(), spawned.err().unwrap_or_default());
        }
        144 => {
            // Never wait here: the event loop must stay free. A child still
            // running fails the check; its watchdog (detached) kills it later.
            let outcome = SECOND_START.take().map(|h| {
                if h.is_finished() {
                    h.join().unwrap_or_else(|_| Err("watchdog panicked".into()))
                } else {
                    Err("child still running".into())
                }
            });
            let err = std::fs::read_to_string(dir().join("child.err")).unwrap_or_default();
            check(
                "second-start-hands-over-and-exits",
                matches!(outcome, Some(Ok(0))),
                format!("{outcome:?}, stderr {err:?}"),
            );
            let reached: Vec<String> = std::fs::read_dir(dir())
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("child-reached-"))
                .collect();
            check("second-start-runs-no-selftest", reached.is_empty(), format!("{reached:?}"));
            let before = recall("tabs-before-child");
            check(
                "second-start-url-opens-tab",
                app.win().tabs.len() as i64 == before + 1
                    && active_url(app).starts_with("https://example.com/?second=1"),
                format!("{} tabs (were {before}), active {}", app.win().tabs.len(), active_url(app)),
            );
            let (now, was) = (windows_of(std::process::id()).len() as i64, recall("windows-before-child"));
            check("second-start-opens-no-window", now == was, format!("{now} top-level windows (were {was})"));
            close_extra_tabs(app);
        }
        145 => {
            // History and suggestions (task 5). Two visits of our own first.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?h=1".into())));
        }
        146 => {
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?h=2".into())));
        }
        147 => {
            let (rows, _) = app.history.list("example.com/?h=");
            let has = |q: &str| rows.iter().any(|e| e.u.starts_with(q) && e.t == "Example Domain");
            check(
                "history-visit-recorded",
                has("https://example.com/?h=1") && has("https://example.com/?h=2"),
                format!("{:?}", rows.iter().map(|e| (&e.u, &e.t)).collect::<Vec<_>>()),
            );
            let flushed = app.history.flush_now(Duration::from_secs(2));
            let file = app.history.reload();
            let kept = |q: &str| file.iter().any(|v| v.u.starts_with(q) && v.ts > 0);
            check(
                "history-survives-reload",
                flushed && kept("https://example.com/?h=1") && kept("https://example.com/?h=2"),
                format!("flushed {flushed}, {} visits in {:?}", file.len(), app.history.path()),
            );
            // Typed in the address bar: WebView2 calls it host-initiated, but
            // it is the user's, so it counts toward frequency.
            let typed: Vec<u8> =
                file.iter().filter(|v| v.u.starts_with("https://example.com/?h=")).map(|v| v.k).collect();
            check(
                "history-typed-visit-counts",
                !typed.is_empty() && typed.iter().all(|&k| k == crate::history::VISIT_USER),
                format!("kinds {typed:?}"),
            );
            let bad = dir().join("history-bad");
            let _ = std::fs::create_dir_all(&bad);
            let lines = "{\"u\":\"https://example.com/good\",\"t\":\"Good\",\"ts\":1700000000}\n\
                         not json at all\n\
                         {\"u\":\"javascript:alert(1)\",\"t\":\"x\",\"ts\":1700000000}\n\
                         {\"u\":\"http://xb.ui/index.html\",\"t\":\"x\",\"ts\":1700000000}\n\
                         {\"u\":\"https://example.com/torn\",\"t\":\"To";
            let written = std::fs::write(bad.join("history.jsonl"), lines);
            let (visits, skipped) = crate::history::load_file(&bad.join("history.jsonl"));
            check(
                "history-bad-lines-skipped",
                written.is_ok() && visits.len() == 1 && visits[0].u == "https://example.com/good" && skipped >= 3,
                format!("{written:?}, kept {:?}, skipped {skipped}", visits.iter().map(|v| &v.u).collect::<Vec<_>>()),
            );
            suggest_type(app, "example.com/?h=1");
        }
        148 => {
            let o = &app.win().overlay;
            let shown = o.mode == Mode::Suggest && o.view().is_some_and(visible);
            check("suggest-shows-for-prefix", shown, format!("mode {:?}", o.mode));
            match o.first_show {
                Some(t) => log(&format!("INFO overlay first show {} ms (build to visible)", t.as_millis())),
                None => check("overlay-first-show-timed", false, "no first show"),
            }
            if let Some(v) = o.view() {
                let (x, y, w, h) = bounds_of(app, v);
                check(
                    "suggest-sits-under-address",
                    (y - (crate::app::UI_HEIGHT - 4.0)).abs() < 1.5 && (h - 70.0).abs() < 1.5 && w >= 359.0 && x >= 0.0,
                    format!("({x},{y},{w},{h})"),
                );
                let s = settings_of(v);
                check("overlay-no-devtools-keys-zoom", s == (false, false, false), format!("{s:?}"));
            }
            eval(
                app.win().overlay.view(),
                "suggest-rows-and-no-focus",
                "(() => { const s = document.querySelector('#suggest li:not([data-search]) span'); \
                 return `rows=${document.querySelectorAll('#suggest li:not([data-search])').length};focus=${document.hasFocus()};first=${s ? s.textContent : ''}`; })()",
                |r| {
                    check(
                        "suggest-rows-and-no-focus",
                        field(&r, "rows") == "1"
                            && field(&r, "focus") == "false"
                            && field(&r, "first").starts_with("https://example.com/?h=1"),
                        &r,
                    );
                },
            );
            ui_eval(
                app,
                "suggest-address-keeps-focus",
                "`el=${document.activeElement.id};focus=${document.hasFocus()}`",
                |r| {
                    check(
                        "suggest-address-keeps-focus",
                        field(&r, "el") == "address" && field(&r, "focus") == "true",
                        &r,
                    );
                },
            );
            address_key(app, "ArrowDown");
        }
        149 => {
            ui_eval(app, "suggest-down-fills-address", "document.getElementById('address').value", |r| {
                check("suggest-down-fills-address", r.starts_with("https://example.com/?h=1"), &r);
            });
            eval(
                app.win().overlay.view(),
                "suggest-down-marks-row",
                "`${document.querySelector('#suggest li').hasAttribute('data-sel')}`",
                |r| {
                    check("suggest-down-marks-row", r == "true", &r);
                },
            );
            address_key(app, "Enter");
        }
        150 => {
            check("suggest-enter-navigates", active_url(app).starts_with("https://example.com/?h=1"), active_url(app));
            check("suggest-closed-after-pick", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            suggest_type(app, "example");
        }
        151 => {
            check(
                "suggest-open-for-esc",
                app.win().overlay.mode == Mode::Suggest,
                format!("mode {:?}", app.win().overlay.mode),
            );
            // The address box is an expanded combobox, and a hidden status line
            // tells a screen reader how many suggestions there are.
            ui_eval(
                app,
                "suggest-open-expands-the-combobox-and-counts",
                "`role=${document.getElementById('address').getAttribute('role')};exp=${document.getElementById('address').getAttribute('aria-expanded')};\
                 say=${document.getElementById('suggest-status').textContent}`",
                |r| {
                    let say = field(&r, "say");
                    let n: u32 = say.split(' ').next().and_then(|n| n.parse().ok()).unwrap_or(0);
                    let word = if n == 1 { "suggestion" } else { "suggestions" };
                    check(
                        "suggest-open-expands-the-combobox-and-counts",
                        field(&r, "role") == "combobox"
                            && field(&r, "exp") == "true"
                            && n >= 1
                            && say == format!("{n} {word}"),
                        &r,
                    );
                },
            );
            address_key(app, "Escape");
        }
        152 => {
            check("suggest-esc-closes", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            ui_eval(
                app,
                "suggest-esc-collapses-the-combobox",
                "`exp=${document.getElementById('address').getAttribute('aria-expanded')};say=${document.getElementById('suggest-status').textContent}`",
                |r| {
                    check(
                        "suggest-esc-collapses-the-combobox",
                        field(&r, "exp") == "false" && field(&r, "say").is_empty(),
                        &r,
                    );
                },
            );
            ui_eval(
                app,
                "suggest-esc-keeps-text-and-focus",
                "`v=${document.getElementById('address').value};el=${document.activeElement.id};focus=${document.hasFocus()}`",
                |r| {
                    check(
                        "suggest-esc-keeps-text-and-focus",
                        field(&r, "v") == "example" && field(&r, "el") == "address" && field(&r, "focus") == "true",
                        &r,
                    );
                },
            );
            type_in_focused_address(app, "example");
        }
        153 => {
            check(
                "suggest-open-for-tab-switch",
                app.win().overlay.mode == Mode::Suggest,
                format!("mode {:?}", app.win().overlay.mode),
            );
            press(app, vk::T, CTRL);
            check("suggest-closes-on-tab-switch", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            close_extra_tabs(app);
        }
        154 => {
            // Typed a step later: the closed tab's focus moves settle first
            // (focus leaving the address closes the list, as it should).
            suggest_type(app, "example");
        }
        155 => {
            check(
                "suggest-open-for-navigation",
                app.win().overlay.mode == Mode::Suggest,
                format!("mode {:?}", app.win().overlay.mode),
            );
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?h=3".into())));
            check("suggest-closes-on-navigation", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
        }
        156 => {
            suggest_type(app, "example");
        }
        157 => {
            check(
                "suggest-open-for-resize",
                app.win().overlay.mode == Mode::Suggest,
                format!("mode {:?}", app.win().overlay.mode),
            );
            let (w, h) = logical_size(app);
            remember("pre-resize-w", w as i64);
            remember("pre-resize-h", h as i64);
            app.win().window.set_inner_size(LogicalSize::new(w - 100.0, h));
        }
        158 => {
            check("suggest-closes-on-resize", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            let (w, h) = (recall("pre-resize-w") as f64, recall("pre-resize-h") as f64);
            app.win().window.set_inner_size(LogicalSize::new(w, h));
            press(app, crate::page_tools::keys::F11, NONE);
        }
        159 => {
            // From F11: leaving fullscreen resizes and moves the window, and
            // those events (delivered after this handler) must not close it.
            press(app, vk::H, CTRL);
        }
        160 => {
            let o = &app.win().overlay;
            check(
                "ctrl-h-leaves-fullscreen-and-stays-open",
                !app.win().fullscreen.on() && app.win().window.fullscreen().is_none() && o.mode == Mode::History,
                format!("{:?} mode {:?}", app.win().fullscreen, o.mode),
            );
            check(
                "ctrl-h-opens-history",
                o.mode == Mode::History && o.view().is_some_and(visible),
                format!("mode {:?}", o.mode),
            );
            if let Some(v) = o.view() {
                let (x, y, w, h) = bounds_of(app, v);
                let (ww, _) = logical_size(app);
                check(
                    "history-panel-place",
                    (y - (crate::app::UI_HEIGHT + 4.0)).abs() < 1.5 && (x + w - (ww - 8.0)).abs() < 1.5 && h > 100.0,
                    format!("({x},{y},{w},{h}) in width {ww}"),
                );
            }
            eval(
                app.win().overlay.view(),
                "history-list-shown-and-focused",
                "`rows=${document.querySelectorAll('#h-list li').length};el=${document.activeElement.id};focus=${document.hasFocus()}`",
                |r| {
                    check(
                        "history-list-shown-and-focused",
                        num(&r, "rows") >= 3.0 && field(&r, "el") == "h-search" && field(&r, "focus") == "true",
                        &r,
                    );
                },
            );
            remember("history-pages", app.history.pages() as i64);
            history_keyboard_checks(app);
            // × arms the delete, the second click deletes the newest address.
            // The button has the focus first, as it has for a keyboard user.
            overlay_js(
                app,
                "(() => { const b = document.querySelector('#h-list li button:last-child'); b.focus(); b.click(); b.click(); })()",
            );
        }
        161 => {
            history_focus_after_delete_check(app);
            let (pages, was) = (app.history.pages() as i64, recall("history-pages"));
            check(
                "history-delete-one",
                pages == was - 1 && app.win().overlay.mode == Mode::History,
                format!("{pages} pages (were {was}), mode {:?}", app.win().overlay.mode),
            );
            page_js(app, "document.cookie = 'xbtest=1; max-age=3600; path=/'");
            let planted = app.closed.len() == 0;
            if planted {
                // A suite that starts at step 145 has closed no page yet. The
                // check at 162 then only proves that the list is emptied, not
                // that a page the user closed is forgotten: the log says so.
                log("INFO step 161: no page was closed before it, so one closed tab is planted");
                app.closed.push("https://example.com/?closed=1", 0);
            }
            remember("closed-planted", i64::from(planted));
            remember("closed-before-delete", app.closed.len() as i64);
            overlay_js(
                app,
                "document.getElementById('h-delete-all').click(); document.getElementById('h-yes').click();",
            );
        }
        162 => {
            let flushed = app.history.flush_now(Duration::from_secs(2));
            let file = app.history.reload();
            check(
                "history-delete-all",
                flushed && app.history.pages() == 0 && file.is_empty(),
                format!("flushed {flushed}, {} pages, {} visits on disk", app.history.pages(), file.len()),
            );
            let was = recall("closed-before-delete");
            check(
                "history-delete-all-forgets-closed-tabs",
                was > 0 && app.closed.len() == 0,
                format!(
                    "{} closed tabs remembered (were {was}{})",
                    app.closed.len(),
                    if recall("closed-planted") == 1 { ", the one planted by step 161" } else { "" }
                ),
            );
            page_eval(app, "clear-data-cookie-set-first", "document.cookie", |r| {
                check("clear-data-cookie-set-first", r.contains("xbtest=1"), &r);
            });
            app.history.record("https://example.com/?dummy=1", "dummy", true);
            overlay_js(app, "document.getElementById('h-clear').click(); document.getElementById('h-yes').click();");
        }
        163 => {
            let flushed = app.history.flush_now(Duration::from_secs(2));
            let file = app.history.reload();
            check(
                "clear-data-succeeds-and-empties-history",
                app.win().overlay.cleared == Some(true) && flushed && app.history.pages() == 0 && file.is_empty(),
                format!(
                    "cleared {:?}, {} pages, {} on disk, mode {:?}, foreground {}",
                    app.win().overlay.cleared,
                    app.history.pages(),
                    file.len(),
                    app.win().overlay.mode,
                    crate::native::is_foreground(&app.win().window)
                ),
            );
            overlay_js(app, "document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
            // A marker the new document does not have (step 164's gate).
            page_js(app, "window.__r = 1; location.reload()");
        }
        164 => {
            check("history-esc-closes", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            page_eval(app, "clear-data-cookie-gone", "document.cookie", |r| {
                check("clear-data-cookie-gone", !r.contains("xbtest"), &r);
            });
            // Who started a navigation, as WebView2 reports it. A real script
            // navigation here would not do: the probe's SendInput keys give
            // the page user activation, which WebView2 reports as the user's.
            use crate::app::PageEvent;
            use crate::history::{VISIT_AUTO, VISIT_USER};
            if let Some(id) = app.win().tabs.active() {
                let (script, redirected) = (u64::MAX - 2, u64::MAX - 1);
                let visit = |nav, url: &str| PageEvent::Visited { url: url.into(), title: "T".into(), nav };
                app.handle(UserEvent::Page(id, PageEvent::Navigating { nav: script, user: false }));
                app.handle(UserEvent::Page(id, visit(script, "https://example.com/?by=script")));
                // A link click whose redirect starts again under the same id.
                app.handle(UserEvent::Page(id, PageEvent::Navigating { nav: redirected, user: true }));
                app.handle(UserEvent::Page(id, PageEvent::Navigating { nav: redirected, user: false }));
                app.handle(UserEvent::Page(id, visit(redirected, "https://example.com/?by=click")));
            }
            let flushed = app.history.flush_now(Duration::from_secs(2));
            let file = app.history.reload();
            let kind = |q: &str| file.iter().find(|v| v.u.ends_with(q)).map(|v| v.k);
            check(
                "history-who-started-decides-count",
                flushed && kind("?by=script") == Some(VISIT_AUTO) && kind("?by=click") == Some(VISIT_USER),
                format!("flushed {flushed}, script {:?}, click {:?}", kind("?by=script"), kind("?by=click")),
            );
        }
        // ---- bookmarks (task 6): one contiguous block ----
        165 => {
            app.bookmarks.ensure_loaded();
            check("bm-file-starts-empty", app.bookmarks.items().is_empty(), format!("{:?}", app.bookmarks.items()));
            ui_eval(
                app,
                "bm-star-enabled-and-labelled",
                "(() => { const b = document.getElementById('bm-star'); \
                 return `disabled=${b.disabled};pressed=${b.getAttribute('aria-pressed')};label=${b.getAttribute('aria-label')};tab=${b.tabIndex}`; })()",
                |r| {
                    check(
                        "bm-star-enabled-and-labelled",
                        field(&r, "disabled") == "false"
                            && field(&r, "pressed") == "false"
                            && field(&r, "label") == "Bookmark"
                            && field(&r, "tab") == "0",
                        &r,
                    );
                },
            );
            check("bm-altgr-d-is-no-shortcut", Shortcut::from_key(BM_D, ALTGR).is_none(), "AltGr+D mapped");
            let page = page_url(app);
            press(app, BM_D, CTRL);
            check(
                "bm-ctrl-d-adds-the-page",
                app.bookmarks.contains(&page),
                format!("{page} in {:?}", app.bookmarks.items()),
            );
            check(
                "bm-ctrl-d-opens-editor",
                app.win().overlay.mode == Mode::Bookmarks,
                format!("mode {:?}", app.win().overlay.mode),
            );
        }
        166 => {
            let o = &app.win().overlay;
            check("bm-editor-visible", o.view().is_some_and(visible), format!("mode {:?}", o.mode));
            eval(
                app.win().overlay.view(),
                "bm-editor-shown-and-focused",
                "(() => { const t = document.getElementById('bm-title'); \
                 return `shown=${!document.getElementById('bm-edit').hidden};list=${!document.getElementById('bm-list').hidden};\
                 el=${document.activeElement.id};focus=${document.hasFocus()};added=${document.getElementById('bm-heading').textContent.includes('added')}`; })()",
                |r| {
                    check(
                        "bm-editor-shown-and-focused",
                        field(&r, "shown") == "true"
                            && field(&r, "list") == "false"
                            && field(&r, "el") == "bm-title"
                            && field(&r, "focus") == "true"
                            && field(&r, "added") == "true",
                        &r,
                    );
                },
            );
            ui_eval(
                app,
                "bm-star-filled-after-add",
                "document.getElementById('bm-star').getAttribute('aria-pressed')",
                |r| {
                    check("bm-star-filled-after-add", r == "true", &r);
                },
            );
            // Enter in the title field saves and closes.
            overlay_js(
                app,
                "(() => { const t = document.getElementById('bm-title'); t.value = 'Zebra Corner'; \
                 t.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })); })()",
            );
        }
        167 => {
            let page = page_url(app);
            let title = app.bookmarks.items().iter().find(|b| b.url == page).map(|b| b.title.clone());
            check(
                "bm-editor-enter-renames-and-closes",
                overlay_closed(app) && title.as_deref() == Some("Zebra Corner"),
                format!("title {title:?}, mode {:?}", app.win().overlay.mode),
            );
            let flushed = crate::store::flush(Duration::from_secs(5));
            let on_disk = bm_file(app);
            let titled = on_disk.as_ref().and_then(|v| v["items"].as_array()).is_some_and(|a| {
                a.iter().any(|i| i["url"] == page.as_str() && i["title"] == "Zebra Corner" && i["added"].is_u64())
            });
            check(
                "bm-rename-persists-in-file",
                flushed && titled && on_disk.as_ref().is_some_and(|v| v["v"] == 1),
                format!("flushed {flushed}, {on_disk:?}"),
            );
            press(app, BM_D, CTRL);
        }
        168 => {
            check(
                "bm-ctrl-d-on-bookmarked-opens-editor",
                app.win().overlay.mode == Mode::Bookmarks,
                format!("mode {:?}", app.win().overlay.mode),
            );
            eval(
                app.win().overlay.view(),
                "bm-ctrl-d-focuses-remove",
                "`el=${document.activeElement.id};edit=${document.getElementById('bm-heading').textContent.includes('Edit')};title=${document.getElementById('bm-title').value}`",
                |r| {
                    check(
                        "bm-ctrl-d-focuses-remove",
                        field(&r, "el") == "bm-remove"
                            && field(&r, "edit") == "true"
                            && field(&r, "title") == "Zebra Corner",
                        &r,
                    );
                },
            );
            // Enter on the focused button is a click on it.
            overlay_js(app, "document.getElementById('bm-remove').click()");
        }
        169 => {
            let page = page_url(app);
            check(
                "bm-remove-in-editor",
                !app.bookmarks.contains(&page) && overlay_closed(app),
                format!("mode {:?}", app.win().overlay.mode),
            );
            ui_eval(
                app,
                "bm-star-empty-after-remove",
                "document.getElementById('bm-star').getAttribute('aria-pressed')",
                |r| {
                    check("bm-star-empty-after-remove", r == "false", &r);
                },
            );
            ui_js(app, "document.getElementById('bm-star').click()");
        }
        170 => {
            let page = page_url(app);
            check(
                "bm-star-click-adds-and-opens-editor",
                app.bookmarks.contains(&page) && app.win().overlay.mode == Mode::Bookmarks,
                format!("mode {:?}", app.win().overlay.mode),
            );
            if let Some(v) = app.win().overlay.view() {
                let (x, y, w, h) = bounds_of(app, v);
                check(
                    "bm-editor-hangs-under-star",
                    (y - (crate::app::UI_HEIGHT - 2.0)).abs() < 1.5 && w > 200.0 && h > 100.0,
                    format!("({x},{y},{w},{h})"),
                );
                let right = x + w;
                ui_eval(
                    app,
                    "bm-editor-right-edge-at-star",
                    "Math.round(document.getElementById('bm-star').getBoundingClientRect().right)",
                    move |r| {
                        let star: f64 = r.parse().unwrap_or(f64::NAN);
                        check(
                            "bm-editor-right-edge-at-star",
                            (star - right).abs() < 2.0,
                            format!("star right {r}, editor right {right}"),
                        );
                    },
                );
            }
            app.bookmarks.add("https://example.com/?bm=zebra", "Zebra crossing");
            app.bookmarks.add("https://example.com/?bm=alpha", "Alpha page");
            overlay_js(app, "document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
        }
        171 => {
            check("bm-esc-closes-editor", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            press(app, BM_O, CTRL_SHIFT);
        }
        172 => {
            let o = &app.win().overlay;
            check(
                "bm-ctrl-shift-o-opens-list",
                o.mode == Mode::Bookmarks && o.view().is_some_and(visible),
                format!("mode {:?}", o.mode),
            );
            if let Some(v) = o.view() {
                let (x, y, w, h) = bounds_of(app, v);
                let (ww, _) = logical_size(app);
                check(
                    "bm-list-panel-place",
                    (y - (crate::app::UI_HEIGHT + 4.0)).abs() < 1.5 && (x + w - (ww - 8.0)).abs() < 1.5 && h > 100.0,
                    format!("({x},{y},{w},{h}) in width {ww}"),
                );
            }
            eval(
                app.win().overlay.view(),
                "bm-list-shown-and-focused",
                "`rows=${document.querySelectorAll('#bm-rows li').length};el=${document.activeElement.id};focus=${document.hasFocus()};edit=${document.getElementById('bm-edit').hidden}`",
                |r| {
                    check(
                        "bm-list-shown-and-focused",
                        num(&r, "rows") == 3.0
                            && field(&r, "el") == "bm-search"
                            && field(&r, "focus") == "true"
                            && field(&r, "edit") == "true",
                        &r,
                    );
                },
            );
            overlay_js(
                app,
                "(() => { const s = document.getElementById('bm-search'); s.value = 'zebra'; \
                 s.dispatchEvent(new Event('input', { bubbles: true })); })()",
            );
        }
        173 => {
            eval(
                app.win().overlay.view(),
                "bm-list-filter",
                "(() => { const s = document.querySelector('#bm-rows li button span'); \
                 return `rows=${document.querySelectorAll('#bm-rows li').length};first=${s ? s.textContent : ''};q=${document.getElementById('bm-search').value}`; })()",
                |r| {
                    check(
                        "bm-list-filter",
                        num(&r, "rows") == 1.0 && field(&r, "first") == "Zebra crossing" && field(&r, "q") == "zebra",
                        &r,
                    );
                },
            );
            remember("bm-tabs", app.win().tabs.len() as i64);
            // Ctrl+click: a new tab.
            overlay_js(
                app,
                "document.querySelector('#bm-rows li button').dispatchEvent(new MouseEvent('click', { bubbles: true, ctrlKey: true }))",
            );
        }
        174 => {
            check(
                "bm-list-ctrl-click-opens-new-tab",
                app.win().tabs.len() as i64 == recall("bm-tabs") + 1
                    && active_url(app).starts_with("https://example.com/?bm=zebra")
                    && overlay_closed(app),
                format!(
                    "{} tabs (were {}), {}, mode {:?}",
                    app.win().tabs.len(),
                    recall("bm-tabs"),
                    active_url(app),
                    app.win().overlay.mode
                ),
            );
            press(app, BM_O, CTRL_SHIFT);
        }
        175 => {
            eval(
                app.win().overlay.view(),
                "bm-list-reopens-unfiltered",
                "`rows=${document.querySelectorAll('#bm-rows li').length};q=${document.getElementById('bm-search').value}`",
                |r| {
                    check("bm-list-reopens-unfiltered", num(&r, "rows") == 3.0 && field(&r, "q").is_empty(), &r);
                },
            );
            overlay_js(
                app,
                "(() => { const s = document.getElementById('bm-search'); s.value = 'alpha'; \
                 s.dispatchEvent(new Event('input', { bubbles: true })); })()",
            );
        }
        176 => {
            eval(
                app.win().overlay.view(),
                "bm-list-filter-by-title",
                "`rows=${document.querySelectorAll('#bm-rows li').length}`",
                |r| {
                    check("bm-list-filter-by-title", r == "rows=1", &r);
                },
            );
            // A plain click opens it in the active tab.
            overlay_js(app, "document.querySelector('#bm-rows li button').click()");
        }
        177 => {
            check(
                "bm-list-click-opens-in-active-tab",
                app.win().tabs.len() as i64 == recall("bm-tabs") + 1
                    && active_url(app).starts_with("https://example.com/?bm=alpha")
                    && overlay_closed(app),
                format!("{} tabs, {}, mode {:?}", app.win().tabs.len(), active_url(app), app.win().overlay.mode),
            );
            press(app, BM_O, CTRL_SHIFT);
        }
        178 => {
            // × arms the delete, the second click deletes (alpha, by its address).
            overlay_js(
                app,
                "(() => { const row = [...document.querySelectorAll('#bm-rows li')].find(li => li.querySelector('button').title.endsWith('?bm=alpha')); \
                 const b = row.querySelector('button:last-child'); b.click(); b.click(); })()",
            );
        }
        179 => {
            check(
                "bm-list-delete-keeps-list-open",
                !app.bookmarks.contains("https://example.com/?bm=alpha")
                    && app.bookmarks.contains("https://example.com/?bm=zebra")
                    && app.win().overlay.mode == Mode::Bookmarks,
                format!(
                    "mode {:?}, {:?}",
                    app.win().overlay.mode,
                    app.bookmarks.items().iter().map(|b| &b.url).collect::<Vec<_>>()
                ),
            );
            eval(
                app.win().overlay.view(),
                "bm-list-after-delete-focus-and-rows",
                "`rows=${document.querySelectorAll('#bm-rows li').length};el=${document.activeElement.id}`",
                |r| {
                    check(
                        "bm-list-after-delete-focus-and-rows",
                        num(&r, "rows") == 2.0 && field(&r, "el") == "bm-search",
                        &r,
                    );
                },
            );
            let flushed = crate::store::flush(Duration::from_secs(5));
            let urls: Vec<String> = bm_file(app)
                .and_then(|v| {
                    v["items"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|i| i["url"].as_str().map(String::from)).collect())
                })
                .unwrap_or_default();
            check(
                "bm-delete-persists-in-file",
                flushed
                    && urls.len() == 2
                    && !urls.iter().any(|u| u.ends_with("?bm=alpha"))
                    && urls.iter().any(|u| u.ends_with("?bm=zebra")),
                format!("flushed {flushed}, {urls:?}"),
            );
            overlay_js(app, "document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
        }
        180 => {
            check("bm-esc-closes-list", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            suggest_type(app, "zebra");
        }
        181 => {
            check(
                "bm-suggestion-opens",
                app.win().overlay.mode == Mode::Suggest,
                format!("mode {:?}", app.win().overlay.mode),
            );
            eval(
                app.win().overlay.view(),
                "bm-suggestion-is-one-marked-row",
                "(() => { const s = document.querySelector('#suggest li:not([data-search]) span:not([role])'); \
                 return `rows=${document.querySelectorAll('#suggest li:not([data-search])').length};star=${document.querySelectorAll('#suggest li span[role=img]').length};\
                 first=${s ? s.textContent : ''};label=${document.querySelector('#suggest li span[role=img]')?.getAttribute('aria-label')}`; })()",
                |r| {
                    check(
                        "bm-suggestion-is-one-marked-row",
                        field(&r, "rows") == "1"
                            && field(&r, "star") == "1"
                            && field(&r, "first").ends_with("?bm=zebra")
                            && field(&r, "label") == "Bookmark",
                        &r,
                    );
                },
            );
            address_key(app, "Escape");
        }
        182 => {
            check("bm-suggestion-esc-closes", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            // A hostile file, loaded by a second store in its own folder.
            let hostile = dir().join("bm-hostile");
            let _ = std::fs::create_dir_all(&hostile);
            let big = "T".repeat(100_000);
            let file = serde_json::json!({"v": 1, "items": [
                {"url": "https://ok.example/", "title": "ok", "added": 5},
                {"url": "javascript:alert(document.cookie)", "title": "x", "added": 1},
                {"url": "file:///C:/Windows/win.ini", "title": "x", "added": 1},
                {"url": "https://big.example/", "title": big, "added": 1},
                // The same page once the login is dropped (a #fragment would
                // be a page of its own: bookmarks keep it).
                {"url": "https://me:pw@ok.example/", "title": "duplicate", "added": 9},
                {"url": 5, "title": "wrong type"},
                null,
                42,
            ]});
            let written = std::fs::write(hostile.join(crate::bookmarks::FILE), file.to_string());
            let mut b = crate::bookmarks::Bookmarks::new(Some(&hostile));
            b.ensure_loaded();
            let urls: Vec<&str> = b.items().iter().map(|i| i.url.as_str()).collect();
            check(
                "bm-hostile-file-loads-sanitized",
                written.is_ok()
                    && urls == ["https://ok.example/", "https://big.example/"]
                    && b.items()[1].title.chars().count() == crate::bookmarks::MAX_TITLE
                    && !b.contains("javascript:alert(document.cookie)"),
                format!("{written:?}, {urls:?}"),
            );
            // Ctrl+D on the (now unbookmarked) alpha page: an editor is open
            // for it; the content page then tries the same commands. A
            // content webview has no IPC handler at all, so they go nowhere
            // (that a page of another origin is refused even where there is
            // a handler is `ui::tests`' job).
            press(app, BM_D, CTRL);
            remember("bm-count", app.bookmarks.items().len() as i64);
            page_js(
                app,
                "try { window.ipc.postMessage('bm-remove'); window.ipc.postMessage('bm-save:evil'); window.ipc.postMessage('bm-star:1:1'); } catch (e) {}",
            );
        }
        183 => {
            check(
                "bm-content-webview-has-no-ipc",
                app.win().overlay.mode == Mode::Bookmarks
                    && app.bookmarks.items().len() as i64 == recall("bm-count")
                    && !app.bookmarks.items().iter().any(|b| b.title == "evil"),
                format!(
                    "mode {:?}, {} bookmarks (were {})",
                    app.win().overlay.mode,
                    app.bookmarks.items().len(),
                    recall("bm-count")
                ),
            );
            overlay_js(app, "document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))");
            close_extra_tabs(app);
        }
        // Downloads, main menu, settings (task 7): one block, last before the finale.
        184 => {
            let port = serve_attachment();
            check("download-server-started", port.is_some(), "no local port");
            remember("dl-port", port.map_or(0, i64::from));
            // Taser counts as in front from here to step 211 whoever uses
            // the desktop (`App::in_front`): the menu and the settings page
            // close on a focus loss, and only these steps should close them.
            app.foreground = Some(true);
            let sc = press(app, vk::F, ALT);
            check("alt-f-is-the-menu-shortcut", sc == Some(Shortcut::Menu), format!("{sc:?}"));
        }
        185 => {
            check(
                "menu-opens-with-alt-f",
                app.win().overlay.mode == Mode::Menu,
                format!("mode {:?}", app.win().overlay.mode),
            );
            let (w, h) = logical_size(app);
            let b =
                app.win().overlay.view().map(|v| bounds_of(app, v)).unwrap_or((f64::NAN, f64::NAN, f64::NAN, f64::NAN));
            let inside = b.0 >= 0.0 && b.1 >= crate::app::UI_HEIGHT && b.0 + b.2 <= w + 0.5 && b.1 + b.3 <= h + 0.5;
            check("menu-is-clamped-inside-the-window", inside, format!("{b:?} in {w}x{h}"));
            overlay_active(app, "menu-focus-starts-on-the-first-item", "new-tab");
            overlay_js(app, &key_js("ArrowDown"));
        }
        186 => {
            overlay_active(app, "menu-arrow-down-moves-on", "new-window");
            overlay_js(app, &format!("{}{}", key_js("ArrowUp"), key_js("ArrowUp")));
        }
        187 => {
            overlay_active(app, "menu-arrow-up-wraps-to-the-last-item", "exit");
            overlay_js(app, &key_js("Escape"));
        }
        188 => {
            check("menu-esc-closes", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            page_eval(app, "menu-esc-returns-focus-to-page", "document.hasFocus()", |r| {
                check("menu-esc-returns-focus-to-page", r == "true", &r);
            });
            let sc = press(app, vk::E, ALT);
            check("alt-e-is-the-menu-shortcut", sc == Some(Shortcut::Menu), format!("{sc:?}"));
        }
        189 => {
            check(
                "menu-opens-with-alt-e",
                app.win().overlay.mode == Mode::Menu,
                format!("mode {:?}", app.win().overlay.mode),
            );
            remember("zoom-before", i64::from(tab_zoom(app)));
            overlay_click(app, "[data-item=zoom-in]");
        }
        190 => {
            let (was, now) = (recall("zoom-before"), i64::from(tab_zoom(app)));
            check(
                "menu-zoom-in-zooms",
                now > was && app.win().overlay.mode == Mode::Menu,
                format!("{was} -> {now}, {:?}", app.win().overlay.mode),
            );
            let shown = format!("{now}%");
            overlay_eval(
                app,
                "menu-shows-the-zoom-percent",
                "document.getElementById('m-zoom').textContent",
                move |r| {
                    check("menu-shows-the-zoom-percent", r == shown, format!("{r} want {shown}"));
                },
            );
            overlay_click(app, "[data-item=zoom-reset]");
        }
        191 => {
            let now = tab_zoom(app);
            check(
                "menu-zoom-reset-resets",
                now == 100 && app.win().overlay.mode == Mode::Menu,
                format!("{now}, {:?}", app.win().overlay.mode),
            );
            overlay_click(app, "[data-item=find]");
        }
        192 => {
            check("menu-find-closes-the-menu", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            // Whether the bar shows cannot be seen from here; an error HRESULT can.
            let hr = crate::native::FIND_START.load(Ordering::Relaxed);
            check(
                "menu-find-start-reports-no-error",
                hr == 0 || hr == 1,
                format!("Find::Start HRESULT {hr:#x} (1: not completed)"),
            );
            ui_js(app, "document.getElementById('menu-btn').click()");
        }
        193 => {
            check(
                "menu-opens-with-its-button",
                app.win().overlay.mode == Mode::Menu,
                format!("mode {:?}", app.win().overlay.mode),
            );
            overlay_click(app, "[data-item=history]");
        }
        194 => {
            check(
                "menu-history-opens-the-history",
                app.win().overlay.mode == Mode::History,
                format!("mode {:?}", app.win().overlay.mode),
            );
            overlay_js(app, &key_js("Escape"));
        }
        195 => {
            check("history-from-menu-esc-closes", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            press(app, vk::F, ALT);
        }
        196 => {
            check(
                "menu-reopens-for-bookmarks",
                app.win().overlay.mode == Mode::Menu,
                format!("mode {:?}", app.win().overlay.mode),
            );
            overlay_click(app, "[data-item=bookmarks]");
        }
        197 => {
            check(
                "menu-bookmarks-opens-the-list",
                app.win().overlay.mode == Mode::Bookmarks,
                format!("mode {:?}", app.win().overlay.mode),
            );
            press(app, vk::F, ALT);
        }
        198 => {
            check(
                "menu-reopens-for-settings",
                app.win().overlay.mode == Mode::Menu,
                format!("mode {:?}", app.win().overlay.mode),
            );
            overlay_click(app, "[data-item=settings]");
        }
        199 => {
            check(
                "menu-settings-opens-the-settings-in-a-tab",
                settings_shows(app)
                    && active_url(app) == crate::url::SETTINGS_URL
                    && app.win().tabs.len() == 2
                    && overlay_closed(app),
                format!("{} tabs, {}, mode {:?}", app.win().tabs.len(), active_url(app), app.win().overlay.mode),
            );
            let s = &app.settings.value;
            check(
                "settings-start-at-the-defaults",
                (s.engine, s.startup, s.autofill)
                    == (crate::settings::Engine::DuckDuckGo, crate::settings::Startup::Last, true)
                    && s.download_dir.is_empty(),
                format!("{s:?}"),
            );
            let all_on = app.win().page_views().all(|(_, v)| crate::native::content_settings(v) == Some((true, false)));
            check(
                "autofill-on-and-password-save-off-by-default",
                all_on && !app.win().views.is_empty(),
                "a view differs",
            );
            let level = app.content_view().and_then(crate::native::tracking);
            check(
                "tracking-prevention-balanced-by-default",
                s.tracking == crate::settings::Tracking::Balanced && level == Some(2),
                format!("{:?} {level:?}", s.tracking),
            );
            check("privacy-features-on-by-default", s.https_only && s.strip_params && s.gpc, format!("{s:?}"));
            settings_eval(
                app,
                "settings-privacy-switches-shown-on",
                "['s-https', 's-strip', 's-gpc', 's-updates'].map((id) => `${id}=${document.getElementById(id)?.checked}`).join(';')",
                |r| {
                    check(
                        "settings-privacy-switches-shown-on",
                        field(&r, "s-https") == "true"
                            && field(&r, "s-strip") == "true"
                            && field(&r, "s-gpc") == "true"
                            && field(&r, "s-updates") == "true",
                        &r,
                    );
                },
            );
            let folder = dir().join("dl");
            let _ = std::fs::create_dir_all(&folder);
            remember("dl-ready", i64::from(folder.is_dir()));
            let mut lit = String::new();
            crate::tabs::push_json_str(&mut lit, &folder.to_string_lossy());
            settings_js(
                app,
                &format!(
                    "document.querySelector('input[name=s-engine][value=google]').click(); \
                     document.querySelector('input[name=s-startup][value=blank]').click(); \
                     document.getElementById('s-autofill').click(); \
                     document.querySelector('input[name=s-tracking][value=strict]').click(); \
                     document.getElementById('s-folder').value = {lit}; \
                     document.getElementById('s-folder-apply').click();"
                ),
            );
        }
        200 => {
            use crate::settings::{Engine, Startup};
            let s = &app.settings.value;
            check(
                "settings-engine-changes",
                s.engine == Engine::Google && crate::settings::engine() == Engine::Google,
                format!("{:?}", s.engine),
            );
            let url = crate::url::search_url("a b");
            check("settings-engine-drives-the-address-bar", url.starts_with("https://www.google.com/search?q=a"), &url);
            check("settings-startup-changes", s.startup == Startup::Blank, format!("{:?}", s.startup));
            check(
                "settings-autofill-off-reaches-open-views",
                app.win().page_views().all(|(_, v)| crate::native::content_settings(v) == Some((false, false))),
                "a view differs",
            );
            let level = app.content_view().and_then(crate::native::tracking);
            check(
                "settings-tracking-strict-reaches-the-profile",
                s.tracking == crate::settings::Tracking::Strict && level == Some(3),
                format!("{:?} {level:?}", s.tracking),
            );
            let want = dir().join("dl");
            check(
                "settings-download-folder-saved",
                s.download_dir == want.to_string_lossy(),
                format!("{:?}", s.download_dir),
            );
            let now = app.win().views.first().and_then(|(_, v)| crate::native::download_folder(v)).unwrap_or_default();
            check("settings-download-folder-reaches-webview2", std::path::Path::new(&now).ends_with("dl"), &now);
            let flushed = crate::store::flush(Duration::from_secs(2));
            let file = crate::store::data_dir()
                .map(|d| d.join("settings.json"))
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            check(
                "settings-are-written-to-settings-json",
                flushed
                    && file.contains("\"v\":1")
                    && file.contains("google")
                    && file.contains("blank")
                    && file.contains("\"autofill\":false")
                    && file.contains("\"tracking\":\"strict\""),
                &file,
            );
            // The page's own scripts reach none of it. (A content tab: the
            // settings tab is the shown one, so the script runs in the first.)
            app.win_mut().overlay.cleared = None;
            let first = app.win().tabs.nth(0).and_then(|id| app.view(id));
            if let Some(v) = first {
                let _ = v.evaluate_script(
                    "for (const m of ['menu-toggle','menu-pick:history','st-engine:bing','st-startup:last','st-autofill:1','st-folder:','st-tracking:basic','st-https:0','st-strip:0','st-gpc:0','st-appearance:dark','st-updates:0','st-section:privacy','st-ready','st-clear','up-start','ov-clear-data']) \
                     { try { window.ipc.postMessage(m); } catch (e) {} }",
                );
            }
        }
        201 => {
            let s = &app.settings.value;
            check(
                "content-ipc-cannot-reach-menu-or-settings",
                settings_shows(app)
                    && s.engine == crate::settings::Engine::Google
                    && s.startup == crate::settings::Startup::Blank
                    && !s.autofill
                    && s.tracking == crate::settings::Tracking::Strict
                    && !s.download_dir.is_empty()
                    && s.https_only
                    && s.strip_params
                    && s.gpc
                    && s.appearance == crate::settings::Appearance::System
                    && s.update_check
                    && app.win().overlay.cleared.is_none(),
                format!("{:?} {s:?} {:?}", app.win().tabs.active(), app.win().overlay.cleared),
            );
            if let Some(tab) = app.win().tabs.settings_tab() {
                crate::settings::on_command(
                    app,
                    tab,
                    crate::settings::SettingsCmd::Tracking(crate::settings::Tracking::Off),
                );
            }
            close_settings(app);
            press(app, vk::T, CTRL);
        }
        202 => {
            check("settings-tab-closes", settings_gone(app), format!("{} tabs", app.win().tabs.len()));
            let level = app.content_view().and_then(crate::native::tracking);
            check(
                "settings-tracking-off-reaches-the-content-profile",
                app.settings.value.tracking == crate::settings::Tracking::Off && level == Some(0),
                format!("{:?} {level:?}", app.settings.value.tracking),
            );
            let new_view =
                app.win().views.last().is_some_and(|(_, v)| crate::native::content_settings(v) == Some((false, false)));
            check("autofill-off-reaches-new-tabs", new_view, "the new tab's webview differs");
            let port = recall("dl-port");
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate(format!("http://127.0.0.1:{port}/xb-test.txt")),
            ));
        }
        203 => {
            let d = &app.downloads;
            check(
                "download-started-and-finished",
                d.started == 1 && d.completed == 1 && d.failed == 0 && d.active == 0,
                format!("{d:?}"),
            );
            let text = d.last_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
            check("download-file-has-the-served-bytes", text == DOWNLOAD_BODY, &text);
            let in_folder = d.last_file.as_ref().is_some_and(|f| f.parent().is_some_and(|p| p.ends_with("dl")));
            check("download-lands-in-the-chosen-folder", in_folder, format!("{:?}", d.last_file));
            ui_eval(
                app,
                "downloads-button-shows-after-a-download",
                "String(!document.getElementById('downloads-btn').hidden)",
                |r| {
                    check("downloads-button-shows-after-a-download", r == "true", &r);
                },
            );
            // A plain file does not meet WebView2's own flyout: Taser's page is
            // where it shows (a program's does open it, step 468).
            let open = app.active_view().is_some_and(crate::native::downloads_open);
            check("download-flyout-stays-shut-for-a-plain-file", !open, "open");
            let sc = press(app, vk::J, CTRL);
            check("ctrl-j-is-the-downloads-shortcut", sc == Some(Shortcut::Downloads), format!("{sc:?}"));
        }
        204 => {
            check(
                "ctrl-j-opens-the-downloads-page",
                app.win().overlay.mode == Mode::Downloads,
                format!("mode {:?}", app.win().overlay.mode),
            );
            press(app, vk::J, CTRL);
        }
        205 => {
            check(
                "ctrl-j-closes-the-downloads-page",
                overlay_closed(app),
                format!("mode {:?}", app.win().overlay.mode),
            );
            press(app, vk::F, ALT);
            overlay_click(app, "[data-item=downloads]");
        }
        206 => {
            check(
                "menu-downloads-opens-the-downloads-page",
                app.win().overlay.mode == Mode::Downloads && !flyout_open(app),
                format!("mode {:?}", app.win().overlay.mode),
            );
            press(app, vk::J, CTRL);
        }
        207 => {
            check(
                "ctrl-j-closes-the-page-the-menu-opened",
                overlay_closed(app),
                format!("mode {:?}", app.win().overlay.mode),
            );
            crate::settings::open(app, None);
        }
        208 => {
            let open = flyout_open(app);
            check("download-flyout-stays-shut-through-the-page", !open, "open");
            // Back to the defaults through the page, then clear browsing data from it.
            app.win_mut().overlay.cleared = None;
            settings_js(
                app,
                "document.querySelector('input[name=s-engine][value=duckduckgo]').click(); \
                 document.querySelector('input[name=s-startup][value=last]').click(); \
                 document.getElementById('s-autofill').click(); \
                 document.querySelector('input[name=s-tracking][value=balanced]').click(); \
                 document.getElementById('s-folder-reset').click(); \
                 document.getElementById('s-clear').click(); document.getElementById('s-yes').click();",
            );
        }
        209 => {
            use crate::settings::{Engine, Startup};
            let s = &app.settings.value;
            check(
                "settings-go-back-to-the-defaults",
                (s.engine, s.startup, s.autofill) == (Engine::DuckDuckGo, Startup::Last, true)
                    && s.download_dir.is_empty(),
                format!("{s:?}"),
            );
            check(
                "settings-engine-restored-for-the-address-bar",
                crate::url::search_url("a").starts_with(crate::url::SEARCH_URL),
                crate::url::search_url("a"),
            );
            let all_on = app.win().page_views().all(|(_, v)| crate::native::content_settings(v) == Some((true, false)));
            check("autofill-back-on-and-password-save-still-off", all_on, "a view differs");
            let level = app.content_view().and_then(crate::native::tracking);
            check(
                "settings-tracking-back-to-balanced",
                s.tracking == crate::settings::Tracking::Balanced && level == Some(2),
                format!("{:?} {level:?}", s.tracking),
            );
            check(
                "settings-clear-data-clears",
                app.win().overlay.cleared == Some(true),
                format!("{:?}", app.win().overlay.cleared),
            );
            // A hostile settings.json costs only its fields; an oversize one is ignored.
            let hostile = dir().join("hostile");
            let _ = std::fs::create_dir_all(&hostile);
            let _ = std::fs::write(
                hostile.join("settings.json"),
                r#"{"v":1,"engine":"evil","startup":"blank","autofill":"x","download_dir":"..\\x","tracking":"none"}"#,
            );
            let read = crate::settings::State::open(Some(&hostile));
            let v = &read.value;
            check(
                "hostile-settings-file-is-sanitized",
                (v.engine, v.startup, v.autofill) == (Engine::DuckDuckGo, Startup::Blank, true)
                    && v.download_dir.is_empty()
                    && v.tracking == crate::settings::Tracking::Balanced,
                format!("{v:?}"),
            );
            close_settings(app);
        }
        210 => {
            check(
                "settings-tab-closes-with-its-page-used",
                settings_gone(app) && overlay_closed(app),
                format!("{} tabs, mode {:?}", app.win().tabs.len(), app.win().overlay.mode),
            );
            press(app, vk::F, ALT);
            overlay_click(app, "[data-item=print]");
        }
        211 => {
            check("menu-print-closes-the-menu", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            app.foreground = None;
            let shown = app.active_view().is_some_and(crate::native::print);
            check("print-preview-opens", shown, "ShowPrintUI failed");
        }
        // Security indicators and policy (src/policy.rs). No application is
        // ever started here: launches go to a recorder.
        212 => {
            // The menu block opened a second tab (Ctrl+T, the print preview
            // is up in it): back to one tab. (Not when the suite starts here:
            // the last tab closing would quit.)
            if app.win().tabs.len() > 1 {
                app.handle(UserEvent::Shortcut(here(app), Shortcut::CloseTab));
            }
            LAUNCHED.lock().unwrap().clear();
            app.policy.launch.set_launcher(record_launch);
            // Served from this process: WebView2 moves a public http address
            // to https by itself when the site has it (example.com does).
            let port = serve_http_page();
            check("policy-http-server-started", port.is_ok(), format!("{port:?}"));
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate(format!("http://127.0.0.1:{}/policy", port.unwrap_or(0))),
            ));
        }
        213 => {
            check(
                "policy-loopback-page-loaded",
                active_url(app).starts_with("http://127.0.0.1:") && active_title(app) == "Plain",
                active_url(app),
            );
            // http to this machine itself: no warning, and no lock either.
            ui_eval(app, "indicator-loopback-http-is-neutral", SECURITY_JS, |r| {
                check(
                    "indicator-loopback-http-is-neutral",
                    field(&r, "hidden") == "true" && field(&r, "state").is_empty() && num(&r, "w") == 0.0,
                    &r,
                );
            });
            // A public address that has no https to be moved to. HTTPS-only
            // would try (and fail) https first: off for this one (the
            // privacy steps take it on).
            crate::privacy::set(false, true, true);
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate("http://www.msftconnecttest.com/connecttest.txt".into()),
            ));
        }
        214 => {
            let s = &app.settings.value;
            crate::privacy::set(s.https_only, s.strip_params, s.gpc);
            check(
                "policy-http-page-loaded",
                active_url(app).starts_with("http://www.msftconnecttest.com/"),
                active_url(app),
            );
            ui_eval(app, "indicator-http-says-not-secure", SECURITY_JS, |r| {
                check(
                    "indicator-http-says-not-secure",
                    field(&r, "state") == "insecure"
                        && field(&r, "text") == "Not secure"
                        && field(&r, "hidden") == "false"
                        && num(&r, "w") > 0.0,
                    &r,
                );
                // No control and no picture role: the meaning is the status text.
                check(
                    "indicator-http-has-a-name",
                    field(&r, "tag") == "DIV"
                        && field(&r, "role").is_empty()
                        && field(&r, "live") == "polite"
                        && field(&r, "name").contains("HTTP")
                        && field(&r, "reload") == "false",
                    &r,
                );
            });
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?policy".into())));
        }
        215 => {
            check("policy-https-page-loaded", active_url(app).starts_with("https://example.com/"), active_url(app));
            ui_eval(app, "indicator-https-shows-lock", SECURITY_JS, |r| {
                check(
                    "indicator-https-shows-lock",
                    field(&r, "state") == "secure"
                        && field(&r, "lock") == "block"
                        && field(&r, "text").is_empty()
                        && num(&r, "w") > 0.0,
                    &r,
                );
                check(
                    "indicator-https-has-a-name",
                    field(&r, "role").is_empty() && field(&r, "name").contains("HTTPS"),
                    &r,
                );
            });
            page_js(
                app,
                &format!(
                    "Promise.all(['camera', 'microphone', 'geolocation', 'notifications'].map((name) => navigator.permissions.query({{ name }}))) \
                     .then((r) => {{ window.__perm = r.map((s) => s.state).join(','); }}, (e) => {{ window.__perm = 'error ' + e; }}); \
                     document.body.innerHTML = '<a id=\"m\" href=\"{MAIL_URI}\" style=\"position:fixed;inset:0\">mail</a>';"
                ),
            );
        }
        216 => {
            // WebView2 asks about a launch only for a scheme Windows can
            // open: without a mailto handler step 217's gate waits in vain
            // and the launch checks fail; this line says why (issue #57).
            log(&format!(
                "INFO step 216: Windows has a mailto handler: {}",
                crate::native::scheme_has_handler("mailto")
            ));
            // Nothing grants these without WebView2's own question.
            page_eval(app, "permissions-are-never-pre-granted", "`perm=${window.__perm}`", |r| {
                check("permissions-are-never-pre-granted", field(&r, "perm") == "prompt,prompt,prompt,prompt", &r);
            });
            click_page(app);
        }
        217 => {
            // The question closes when its window loses the keyboard: a run
            // with another window in front fails here, and this says why.
            log(&format!(
                "INFO step 217: Taser is the foreground window: {}",
                crate::native::is_foreground(&app.win().window)
            ));
            let now = std::time::Instant::now();
            let id = app.win().tabs.active().unwrap();
            let p = app.policy.launch.pending(now).cloned();
            check(
                "external-launch-with-gesture-waits",
                p.as_ref().is_some_and(|p| {
                    p.tab == id
                        && p.scheme == "mailto"
                        && p.uri == MAIL_URI
                        && p.origin.starts_with("https://example.com")
                }),
                format!("{p:?}"),
            );
            let loading = app.win().tabs.get(id).is_some_and(|t| t.loading);
            check(
                "external-launch-is-cancelled",
                launched().is_empty() && !loading && active_url(app).starts_with("https://example.com/"),
                format!("launched {:?}, loading {loading}, url {}", launched(), active_url(app)),
            );
            let shown = app.win().overlay.view().is_some_and(visible);
            check(
                "launch-question-opens",
                app.win().overlay.mode == Mode::Launch && shown,
                format!("{:?}, visible {shown}", app.win().overlay.mode),
            );
            eval(app.win().overlay.view(), "launch-question-shows-the-request", LAUNCH_JS, |r| {
                check(
                    "launch-question-shows-the-request",
                    field(&r, "hidden") == "false"
                        && field(&r, "scheme") == "mailto"
                        && field(&r, "origin").starts_with("https://example.com")
                        && field(&r, "uri") == MAIL_URI
                        && field(&r, "markup") == "0"
                        && num(&r, "h") > 0.0,
                    &r,
                );
                check("launch-question-starts-on-cancel", field(&r, "focus") == "l-cancel", &r);
            });
            // An answer for anything but the waiting request is refused, and
            // "open" then finds nothing to open.
            let r = app.policy.launch.confirm(id, "mailto:someone-else@example.invalid", now);
            check(
                "external-launch-wrong-uri-refused",
                r == Err(Refused::Mismatch) && launched().is_empty() && app.policy.launch.pending(now).is_none(),
                format!("{r:?}, launched {:?}", launched()),
            );
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Launch(LaunchCmd::Open)));
        }
        218 => {
            check(
                "launch-open-with-nothing-waiting-opens-nothing",
                launched().is_empty() && overlay_closed(app),
                format!("launched {:?}, {:?}", launched(), app.win().overlay.mode),
            );
            click_page(app);
        }
        219 => {
            // The question closes when its window loses the keyboard: a run
            // with another window in front fails here, and this says why.
            log(&format!(
                "INFO step 219: Taser is the foreground window: {}",
                crate::native::is_foreground(&app.win().window)
            ));
            let waits = app.policy.launch.pending(std::time::Instant::now()).is_some();
            check(
                "launch-question-opens-again",
                app.win().overlay.mode == Mode::Launch && waits,
                format!("{:?}, waits {waits}", app.win().overlay.mode),
            );
            overlay_js(app, "document.getElementById('l-cancel').click()");
        }
        220 => {
            let waits = app.policy.launch.pending(std::time::Instant::now()).is_some();
            check(
                "launch-cancel-opens-nothing",
                launched().is_empty() && !waits && overlay_closed(app),
                format!("launched {:?}, waits {waits}, {:?}", launched(), app.win().overlay.mode),
            );
            click_page(app);
        }
        221 => {
            // The page names nothing: Rust opens the request it holds. The
            // question has been up long enough for its button to work.
            overlay_js(app, "document.getElementById('l-open').click()");
        }
        222 => {
            // The question closes when its window loses the keyboard: a run
            // with another window in front fails here, and this says why.
            log(&format!(
                "INFO step 222: Taser is the foreground window: {}",
                crate::native::is_foreground(&app.win().window)
            ));
            let now = std::time::Instant::now();
            let id = app.win().tabs.active().unwrap();
            let waits = app.policy.launch.pending(now).is_some();
            check(
                "launch-open-reaches-the-launcher-once",
                launched() == [MAIL_URI] && !waits && overlay_closed(app),
                format!("launched {:?}, waits {waits}, {:?}", launched(), app.win().overlay.mode),
            );
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Launch(LaunchCmd::Open)));
            let again = app.policy.launch.confirm(id, MAIL_URI, now);
            check(
                "external-launch-one-answer-only",
                again == Err(Refused::NoRequest) && launched().len() == 1,
                format!("{again:?}, launched {:?}", launched()),
            );
            // "Open" right as the question appears is a click meant for the page.
            app.handle(UserEvent::Policy(
                id,
                Event::ExternalLaunch { uri: MAIL_URI.into(), origin: String::new(), user: true },
            ));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Launch(LaunchCmd::Open)));
            let waits = app.policy.launch.pending(std::time::Instant::now()).is_some();
            check(
                "launch-open-too-early-starts-the-wait-again",
                launched().len() == 1 && waits && app.win().overlay.mode == Mode::Launch,
                format!("launched {:?}, waits {waits}, {:?}", launched(), app.win().overlay.mode),
            );
            eval(app.win().overlay.view(), "launch-open-button-waits", LAUNCH_JS, |r| {
                check(
                    "launch-open-button-waits",
                    field(&r, "open") == "disabled" && field(&r, "native") == "false" && field(&r, "failed") == "false",
                    &r,
                );
            });
        }
        223 => {
            // The wait is over by now: only where the answer comes from
            // keeps this one out.
            ui_js(app, "ui.send('launch-open')");
        }
        224 => {
            // The question closes when its window loses the keyboard: a run
            // with another window in front fails here, and this says why.
            log(&format!(
                "INFO step 224: Taser is the foreground window: {}",
                crate::native::is_foreground(&app.win().window)
            ));
            let waits = app.policy.launch.pending(std::time::Instant::now()).is_some();
            check(
                "launch-answer-from-the-strip-is-not-heard",
                launched().len() == 1 && waits && app.win().overlay.mode == Mode::Launch,
                format!("launched {:?}, waits {waits}, {:?}", launched(), app.win().overlay.mode),
            );
            app.policy.launch.set_launcher(|_| false);
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Launch(LaunchCmd::Open)));
        }
        225 => {
            let now = std::time::Instant::now();
            let waited = app.policy.launch.asking(now)
                && app.policy.launch.pending(now).is_none()
                && app.win().overlay.mode == Mode::Launch;
            app.policy.launch.set_launcher(record_launch);
            eval(app.win().overlay.view(), "launch-failure-is-said", LAUNCH_JS, |r| {
                check(
                    "launch-failure-is-said",
                    field(&r, "failed") == "true"
                        && field(&r, "open") == "hidden"
                        && field(&r, "cancel") == "Close"
                        && field(&r, "focus") == "l-cancel",
                    &r,
                );
                check(
                    "launch-question-unknown-page",
                    field(&r, "origin") == "An unknown page" && field(&r, "uri") == MAIL_URI,
                    &r,
                );
            });
            press(app, vk::T, CTRL);
            check(
                "launch-question-closes-on-tab-switch",
                waited
                    && !app.policy.launch.asking(now)
                    && overlay_closed(app)
                    && launched().len() == 1
                    && app.win().tabs.len() == 2,
                format!(
                    "waited {waited}, asking {}, {:?}, launched {:?}, {} tabs",
                    app.policy.launch.asking(now),
                    app.win().overlay.mode,
                    launched(),
                    app.win().tabs.len()
                ),
            );
            app.flush();
            ui_eval(app, "indicator-nothing-on-blank-tab", SECURITY_JS, |r| {
                check(
                    "indicator-nothing-on-blank-tab",
                    field(&r, "hidden") == "true"
                        && field(&r, "state").is_empty()
                        && field(&r, "name").is_empty()
                        && num(&r, "w") == 0.0,
                    &r,
                );
            });
            close_extra_tabs(app);
        }
        226 => {
            // The page's own load-time script: no user gesture. (A script
            // run from the host would count as one.)
            remember("silent-drops", i64::from(app.policy.silent_drops));
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                let _ = v.load_html(&format!(
                    "<!doctype html><title>Auto</title><body>auto<script>location.href = '{MAIL_URI}';</script></body>"
                ));
            }
        }
        227 => {
            let now = std::time::Instant::now();
            let (drops, before) = (i64::from(app.policy.silent_drops), recall("silent-drops"));
            let loading = app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| t.loading);
            check(
                "external-launch-without-gesture-dropped",
                drops == before + 1 && app.policy.launch.pending(now).is_none() && launched().len() == 1 && !loading,
                format!(
                    "drops {drops} (were {before}), waiting {:?}, launched {:?}, loading {loading}",
                    app.policy.launch.pending(now),
                    launched()
                ),
            );
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                let _ = v.load_url("file:///C:/Windows/win.ini");
            }
        }
        228 => {
            let id = app.win().tabs.active().unwrap();
            let loading = app.win().tabs.get(id).is_some_and(|t| t.loading);
            check(
                "file-navigation-cancelled",
                !active_url(app).starts_with("file:") && !loading,
                format!("url {}, loading {loading}", active_url(app)),
            );
            page_eval(
                app,
                "file-navigation-leaves-page",
                "`title=${document.title};file=${location.protocol === 'file:'}`",
                |r| {
                    check(
                        "file-navigation-leaves-page",
                        field(&r, "title") == "Auto" && field(&r, "file") == "false",
                        &r,
                    );
                },
            );
            // What WebView2 reports for a bad certificate, while its own
            // warning page is up.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/?policy-cert".into())));
            let uri = "https://example.com/?policy-cert";
            app.handle(UserEvent::Policy(id, Event::CertError { uri: uri.into(), navs: vec![uri.into()] }));
        }
        229 => {
            check(
                "policy-cert-page-loaded",
                active_url(app).starts_with("https://example.com/?policy-cert"),
                active_url(app),
            );
            ui_eval(app, "indicator-certificate-error", SECURITY_JS, |r| {
                check(
                    "indicator-certificate-error",
                    field(&r, "state") == "cert"
                        && field(&r, "text") == "Certificate error"
                        && field(&r, "name").contains("Certificate"),
                    &r,
                );
            });
            // Something the page loads from another server fails the same
            // way: that says nothing about the other server's own pages.
            let id = app.win().tabs.active().unwrap();
            app.handle(UserEvent::Policy(
                id,
                Event::CertError { uri: "https://example.org/a.png".into(), navs: vec![active_url(app)] },
            ));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.org/?policy".into())));
        }
        230 => {
            ui_eval(app, "indicator-certificate-error-is-per-host", SECURITY_JS, |r| {
                check(
                    "indicator-certificate-error-is-per-host",
                    field(&r, "state") == "secure" && field(&r, "addr").starts_with("https://example.org/"),
                    &r,
                );
            });
            // A host that cannot load: the address box shows what was typed.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://bücher.example/yol".into())));
            app.flush();
            log(&format!("INFO unicode host, right after typing: tab url {:?}", active_url(app)));
            ui_eval(app, "address-box-unicode-host-typed", SECURITY_JS, |r| {
                check(
                    "address-box-unicode-host-typed",
                    field(&r, "addr").is_ascii() && field(&r, "addr").contains("xn--bcher-kva.example"),
                    &r,
                );
                // The lock on screen was example.org's, not this address's.
                check(
                    "indicator-none-until-the-typed-address-loads",
                    field(&r, "state").is_empty() && field(&r, "hidden") == "true",
                    &r,
                );
            });
        }
        231 => {
            log(&format!("INFO unicode host, after the load failed: tab url {:?}", active_url(app)));
            ui_eval(app, "address-box-unicode-host-reported", SECURITY_JS, |r| {
                check(
                    "address-box-unicode-host-reported",
                    field(&r, "addr").is_ascii() && field(&r, "addr").contains("xn--bcher-kva.example"),
                    &r,
                );
                check(
                    "indicator-no-lock-on-an-error-page",
                    field(&r, "state").is_empty() && field(&r, "hidden") == "true",
                    &r,
                );
            });
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.org/?policy-crash".into())));
        }
        232 => {
            let id = app.win().tabs.active().unwrap();
            check(
                "policy-crash-page-loaded",
                active_url(app).starts_with("https://example.org/?policy-crash") && !app.policy.is_crashed(id),
                active_url(app),
            );
            if let Some(v) = app.view(id) {
                cdp(v, "Page.crash", "{}");
            }
        }
        233 => {
            let id = app.win().tabs.active().unwrap();
            check(
                "crashed-tab-is-marked",
                app.policy.is_crashed(id) && app.win().tabs.get(id).is_some_and(|t| !t.loading),
                app.win().tabs.to_json(),
            );
            ui_eval(app, "indicator-crashed-has-a-reload-button", SECURITY_JS, |r| {
                check(
                    "indicator-crashed-has-a-reload-button",
                    field(&r, "state") == "crashed"
                        && field(&r, "reload") == "true"
                        && !field(&r, "text").is_empty()
                        && field(&r, "name").contains("Ctrl+R")
                        && num(&r, "w") > 0.0,
                    &r,
                );
            });
            ui_js(app, "document.getElementById('security-reload').click()");
        }
        234 => {
            let id = app.win().tabs.active().unwrap();
            check(
                "crashed-tab-button-reloads",
                !app.policy.is_crashed(id) && active_url(app).starts_with("https://example.org/?policy-crash"),
                active_url(app),
            );
            page_eval(app, "crashed-tab-page-is-back", "`href=${location.href};state=${document.readyState}`", |r| {
                check(
                    "crashed-tab-page-is-back",
                    field(&r, "href").starts_with("https://example.org/?policy-crash"),
                    &r,
                );
            });
            ui_eval(app, "indicator-after-reload", SECURITY_JS, |r| {
                check("indicator-after-reload", field(&r, "state") == "secure" && field(&r, "reload") == "false", &r);
            });
        }
        235 => {
            // In a step of its own: a crash right behind a script would take
            // the script's answer with it.
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                cdp(v, "Page.crash", "{}");
            }
        }
        236 => {
            let id = app.win().tabs.active().unwrap();
            let crashed = app.policy.is_crashed(id);
            let sc = press(app, vk::R, CTRL);
            check(
                "crashed-tab-marked-again",
                crashed && sc == Some(Shortcut::Reload),
                format!("crashed {crashed}, {sc:?}"),
            );
        }
        237 => {
            let id = app.win().tabs.active().unwrap();
            check("crashed-tab-shortcut-reloads", !app.policy.is_crashed(id), app.win().tabs.to_json());
            page_eval(app, "crashed-tab-page-is-back-again", "`href=${location.href}`", |r| {
                check(
                    "crashed-tab-page-is-back-again",
                    field(&r, "href").starts_with("https://example.org/?policy-crash"),
                    &r,
                );
            });
        }
        238 => {
            if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
                cdp(v, "Page.crash", "{}");
            }
        }
        239 => {
            let id = app.win().tabs.active().unwrap();
            check("crashed-tab-marked-a-third-time", app.policy.is_crashed(id), app.win().tabs.to_json());
            // This load fails: no page comes back to end the mark.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://bücher.example/yol".into())));
        }
        240 => {
            let id = app.win().tabs.active().unwrap();
            check("crashed-mark-ends-with-the-next-navigation", !app.policy.is_crashed(id), active_url(app));
            ui_eval(app, "indicator-after-crash-and-failed-load", SECURITY_JS, |r| {
                check(
                    "indicator-after-crash-and-failed-load",
                    field(&r, "state").is_empty() && field(&r, "reload") == "false" && field(&r, "name").is_empty(),
                    &r,
                );
            });
        }
        // ---- Taser's own error page, not WebView2's ----
        241 => {
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate("https://example.org/?error-page-before".into()),
            ));
        }
        242 => {
            check(
                "error-page-before-loaded",
                active_url(app).starts_with("https://example.org/?error-page-before"),
                active_url(app),
            );
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(ERROR_URL.into())));
        }
        243 => {
            let t = app.win().tabs.active().and_then(|id| app.win().tabs.get(id));
            let (loading, back) = t.map_or((true, false), |t| (t.loading, t.can_back));
            check(
                "error-page-address-kept",
                active_url(app) == ERROR_URL && page_url(app) == ERROR_URL && !loading && back,
                format!("url {}, page {}, loading {loading}, back {back}", active_url(app), page_url(app)),
            );
            page_eval(app, "error-page-shown", ERROR_PAGE_JS, |r| {
                log(&format!("INFO error page: {r}"));
                check(
                    "error-page-shown",
                    field(&r, "doc").starts_with("chrome-error:")
                        && field(&r, "h1") == "This site can't be reached"
                        && field(&r, "url") == ERROR_URL
                        && field(&r, "retry") == "Try again"
                        && field(&r, "retry_vis") == "true"
                        && field(&r, "lang") == "en",
                    &r,
                );
                check(
                    "error-page-is-not-webview2s",
                    field(&r, "edge") == "false" && field(&r, "only_ours") == "true",
                    &r,
                );
                remember("error_page_history", num(&r, "hl") as i64);
            });
            page_js(app, "window.__xbErrorMark = 1");
            ui_eval(app, "error-page-no-lock", SECURITY_JS, |r| {
                check(
                    "error-page-no-lock",
                    field(&r, "state").is_empty() && field(&r, "hidden") == "true" && field(&r, "addr") == ERROR_URL,
                    &r,
                );
            });
            capture(app, "error-page");
        }
        244 => {
            check("error-page-tab-title", active_title(app) == "This site can't be reached", active_title(app));
            page_js(app, "document.getElementById('xb-error-retry').click()");
        }
        245 => {
            check("error-page-retry-keeps-the-address", active_url(app) == ERROR_URL, active_url(app));
            let before = recall("error_page_history");
            page_eval(app, "error-page-retry-reloads", ERROR_PAGE_JS, move |r| {
                // A new error document (the mark is gone), filled again, in
                // the same history entry.
                check(
                    "error-page-retry-reloads",
                    field(&r, "mark") == "undefined"
                        && field(&r, "h1") == "This site can't be reached"
                        && before > 0
                        && num(&r, "hl") as i64 == before,
                    format!("{r}; history before {before}"),
                );
            });
            press(app, vk::LEFT, ALT);
        }
        246 => {
            check(
                "error-page-back",
                active_url(app).starts_with("https://example.org/?error-page-before"),
                active_url(app),
            );
            ui_eval(app, "error-page-back-has-the-lock", SECURITY_JS, |r| {
                check("error-page-back-has-the-lock", field(&r, "state") == "secure", &r);
            });
            press(app, vk::RIGHT, ALT);
        }
        247 => {
            check("error-page-forward", active_url(app) == ERROR_URL, active_url(app));
            page_eval(app, "error-page-forward-shown", ERROR_PAGE_JS, |r| {
                check(
                    "error-page-forward-shown",
                    field(&r, "doc").starts_with("chrome-error:") && field(&r, "h1") == "This site can't be reached",
                    &r,
                );
            });
            ui_eval(app, "error-page-forward-no-lock", SECURITY_JS, |r| {
                check(
                    "error-page-forward-no-lock",
                    field(&r, "state").is_empty() && field(&r, "addr") == ERROR_URL,
                    &r,
                );
            });
        }
        // ---- v0.2 fixes: one contiguous block ----
        248 => {
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.org/?frag".into())));
        }
        249 => {
            press(app, vk::H, CTRL);
        }
        250 => {
            // A jump within the page loads nothing: the list stays up.
            page_js(app, "location.hash = 'x'");
        }
        251 => {
            check(
                "history-stays-open-on-a-fragment-change",
                app.win().overlay.mode == Mode::History,
                format!("mode {:?}, url {}", app.win().overlay.mode, active_url(app)),
            );
            page_eval(app, "history-fragment-change-happened", "`hash=${location.hash}`", |r| {
                check("history-fragment-change-happened", field(&r, "hash") == "#x", &r);
            });
            overlay_js(app, &key_js("Escape"));
        }
        252 => {
            press(app, BM_D, CTRL);
        }
        253 => {
            check(
                "bm-editor-open-before-star-press",
                app.win().overlay.mode == Mode::Bookmarks,
                format!("mode {:?}", app.win().overlay.mode),
            );
            // A press then a click on the star, as a mouse makes them.
            ui_js(
                app,
                "(() => { const b = document.getElementById('bm-star'); \
                 b.dispatchEvent(new PointerEvent('pointerdown', { button: 0, bubbles: true })); b.click(); })()",
            );
        }
        254 => {
            let page = page_url(app);
            check(
                "bm-star-click-closes-the-open-editor",
                overlay_closed(app) && app.bookmarks.contains(&page),
                format!("mode {:?}, {page} kept {}", app.win().overlay.mode, app.bookmarks.contains(&page)),
            );
            // More hosts with certificate errors than are remembered: no
            // https page is secure for the rest of the run, and it is said.
            let id = app.win().tabs.active().unwrap();
            for i in 0..70 {
                let uri = format!("https://bad{i}.example/");
                app.handle(UserEvent::Policy(id, Event::CertError { uri: uri.clone(), navs: vec![uri] }));
            }
            app.flush();
            ui_eval(app, "indicator-distrust-is-said", SECURITY_JS, |r| {
                check(
                    "indicator-distrust-is-said",
                    field(&r, "state") == "cert"
                        && field(&r, "text") == "Certificates are not trusted"
                        && field(&r, "name").contains("until the browser restarts"),
                    &r,
                );
            });
        }
        255 => {
            let id = app.win().tabs.active().unwrap();
            app.handle(UserEvent::Policy(
                id,
                Event::ExternalLaunch { uri: MAIL_URI.into(), origin: String::new(), user: true },
            ));
        }
        256 => {
            log(&format!(
                "INFO step 256: Taser is the foreground window: {}",
                crate::native::is_foreground(&app.win().window)
            ));
            check(
                "launch-question-up-before-menu-click",
                app.win().overlay.mode == Mode::Launch,
                format!("mode {:?}", app.win().overlay.mode),
            );
            // A mouse click on ⋮: the strip takes the keyboard first.
            let _ = app.win().ui.focus();
            ui_js(app, "document.getElementById('menu-btn').click()");
        }
        257 => {
            let now = std::time::Instant::now();
            check(
                "menu-click-answers-the-launch-question-no",
                app.win().overlay.mode == Mode::Menu && !app.policy.launch.asking(now) && launched().len() == 1,
                format!(
                    "mode {:?}, asking {}, launched {:?}",
                    app.win().overlay.mode,
                    app.policy.launch.asking(now),
                    launched()
                ),
            );
            overlay_eval(
                app,
                "menu-from-launch-question-has-the-keyboard",
                "`focus=${document.hasFocus()};item=${document.activeElement.dataset.item || 'none'}`",
                |r| {
                    check(
                        "menu-from-launch-question-has-the-keyboard",
                        field(&r, "focus") == "true" && field(&r, "item") != "none",
                        &r,
                    );
                },
            );
            overlay_js(app, &key_js("Escape"));
        }
        258 => {
            // The start (see `plant_extensions`): leftovers swept, the bad
            // entries dropped and nothing else, the old file kept as .bak,
            // the recorded extension in WebView2 again.
            let root = dir().join("profile").join(crate::extensions::DIR);
            let left: Vec<String> = ext_leftovers().into_iter().filter(|l| root.join(l).exists()).collect();
            check(
                "ext-start-sweeps-unfinished-folders",
                left.is_empty() && root.join(EXT_ID).join("1.0").join("manifest.json").is_file(),
                format!("left {left:?}"),
            );
            let ids: Vec<&str> = app.extensions.records().iter().map(|e| e.id.as_str()).collect();
            check("ext-start-drops-only-the-bad-entries", ids == [EXT_ID], format!("{ids:?}"));
            crate::store::flush(Duration::from_secs(2));
            let file = dir().join("profile").join(crate::extensions::FILE);
            let (now, bak) = (read_text(&file), read_text(&crate::store::sibling(&file, ".bak")));
            check(
                "ext-start-keeps-the-old-file-as-bak",
                bak.contains("not an id") && !now.contains("not an id") && now.contains(EXT_ID),
                format!("file {now}, bak {bak}"),
            );
            let list = app.extensions.list();
            check(
                "ext-start-reconciled",
                app.extensions.reconcile == crate::extensions::Reconcile::Done
                    && list.len() == 1
                    && list[0].id == EXT_ID
                    && list[0].installed
                    && list[0].enabled,
                format!("{:?}, {list:?}", app.extensions.reconcile),
            );
            check(
                "ext-list-hides-the-builtins",
                !list.iter().any(|l| crate::extensions::is_builtin(&l.id)),
                format!("{list:?}"),
            );
            if let Some(v) = app.active_view() {
                crate::native::list_extensions(v, |r| {
                    let ids = r.map(|all| all.into_iter().map(|e| e.id).collect::<Vec<_>>());
                    let ok = ids.as_ref().is_ok_and(|ids| {
                        crate::extensions::BUILTIN.iter().all(|b| ids.iter().any(|i| i == b))
                            && ids.iter().any(|i| i == EXT_ID)
                    });
                    check("ext-content-profile-has-builtins-and-the-extension", ok, format!("{ids:?}"));
                });
            } else {
                check("ext-content-profile-has-builtins-and-the-extension", false, "no content view");
            }
            // (c) The UI strip's and the overlay's profile: nothing added.
            ui_profile_only_builtins(Some(&app.win().ui), "ext-ui-profile-has-only-the-builtins");
            ui_profile_only_builtins(app.win().overlay.view(), "ext-overlay-profile-has-only-the-builtins");
            match serve_ext_page() {
                Ok(port) => remember("ext-port", port as i64),
                Err(e) => check("ext-server-started", false, e),
            }
            // A newer version, added over the recorded one.
            let v2 = root.join(EXT_ID).join("1.1");
            match write_test_extension(&v2, "1.1", true) {
                Ok(()) => {
                    remember("ext-op", crate::extensions::add(app, &v2, crate::extensions::Source::Unpacked) as i64)
                }
                Err(e) => check("ext-test-extension-written", false, e),
            }
        }
        259 => {
            // (a) The id is the one its key gives.
            let outcome = ext_outcome(app, "ext-op");
            let key: serde_json::Value = serde_json::from_str(EXT_MANIFEST).unwrap_or_default();
            let from_key = key["key"].as_str().and_then(crate::extensions::id_from_key);
            let rec = app
                .extensions
                .records()
                .iter()
                .find(|e| e.id == EXT_ID)
                .map(|e| (e.version.clone(), e.dir.ends_with("1.1")));
            check(
                "ext-added-with-the-id-of-its-key",
                outcome == Some(Ok(EXT_ID.to_string()))
                    && from_key.as_deref() == Some(EXT_ID)
                    && rec == Some(("1.1".into(), true))
                    && app.extensions.records().len() == 1,
                format!("outcome {outcome:?}, key {from_key:?}, record {rec:?}"),
            );
            ext_load(app, 1);
        }
        260 => {
            // (b) The rule blocks the ad script, the other one loads, and the
            // content script ran in the page.
            ext_page_check(app, 1, true);
            // (c) ... but in neither the UI strip nor the overlay.
            const MARK_JS: &str = "`mark=${document.documentElement.hasAttribute('data-xbext') || !!document.querySelector('[data-xbext]')};url=${location.protocol}`";
            ui_eval(app, "ext-content-script-not-in-the-ui", MARK_JS, |r| {
                check("ext-content-script-not-in-the-ui", field(&r, "mark") == "false", &r);
            });
            overlay_eval(app, "ext-content-script-not-in-the-overlay", MARK_JS, |r| {
                check("ext-content-script-not-in-the-overlay", field(&r, "mark") == "false", &r);
            });
            // Those documents were loaded before the add; what keeps any
            // later one clean is that the add, with the extension installed
            // and on, still left the UI's profile with only the built-ins.
            ui_profile_only_builtins(Some(&app.win().ui), "ext-ui-profile-still-only-builtins-after-the-add");
            ui_profile_only_builtins(app.win().overlay.view(), "ext-overlay-profile-still-only-builtins-after-the-add");
            remember("ext-op", crate::extensions::set_enabled(app, EXT_ID, false) as i64);
        }
        261 => {
            ext_state_check(app, "ext-disabled", false);
            ext_load(app, 2);
        }
        262 => {
            // (d) Off: the ad script loads and no content script runs.
            ext_page_check(app, 2, false);
            remember("ext-op", crate::extensions::set_enabled(app, EXT_ID, true) as i64);
        }
        263 => {
            ext_state_check(app, "ext-enabled-again", true);
            ext_load(app, 3);
        }
        264 => {
            // (d) On again: blocked again.
            ext_page_check(app, 3, true);
            // The Extensions page, from the menu (a click on ⋮ from the strip).
            let _ = app.win().ui.focus();
            ui_js(app, "document.getElementById('menu-btn').click()");
        }
        265 => {
            check("ext-menu-opens", app.win().overlay.mode == Mode::Menu, format!("mode {:?}", app.win().overlay.mode));
            overlay_click(app, "[data-item=\"extensions\"]");
        }
        266 => {
            check(
                "ext-page-opens-from-the-menu",
                app.win().overlay.mode == Mode::Extensions,
                format!("mode {:?}", app.win().overlay.mode),
            );
            overlay_eval(app, "ext-page-lists-the-extension", EXT_ROW_JS, |r| {
                check(
                    "ext-page-lists-the-extension",
                    field(&r, "rows") == "1"
                        && field(&r, "id") == EXT_ID
                        && field(&r, "text").contains("XB Selftest")
                        && field(&r, "text").contains("Version 1.1")
                        && field(&r, "on") == "true"
                        && field(&r, "role") == "switch"
                        && field(&r, "label") == "On: XB Selftest"
                        && field(&r, "options") == "true"
                        && field(&r, "busy") == "false"
                        && field(&r, "focus") == "switch"
                        && field(&r, "empty") == "true",
                    &r,
                );
            });
            ui_eval(app, "ext-button-shown", "`${document.getElementById('ext-btn').hidden}`", |r| {
                check("ext-button-shown", r == "false", &r);
            });
            check(
                "ext-allowed-in-tabs",
                crate::ext_ui::allowed() == [EXT_ID],
                format!("{:?}", crate::ext_ui::allowed()),
            );
            // Off, with the page's switch.
            overlay_click(app, "#x-list [data-ctl=\"switch\"]");
        }
        267 => {
            ext_page_state_check(app, "ext-page-switch-turns-it-off", false);
            overlay_eval(app, "ext-page-row-off", EXT_ROW_JS, |r| {
                check(
                    "ext-page-row-off",
                    field(&r, "on") == "false"
                        && field(&r, "options") == "false"
                        && field(&r, "busy") == "false"
                        && field(&r, "state").is_empty()
                        && field(&r, "focus") == "switch",
                    &r,
                );
            });
            ui_eval(app, "ext-button-hidden-when-off", "`${document.getElementById('ext-btn').hidden}`", |r| {
                check("ext-button-hidden-when-off", r == "true", &r);
            });
            // A page of a disabled extension: refused in a tab. (Loaded
            // from Rust: a web page's own script navigating there is
            // stopped by Chromium before Taser sees it.)
            if let Some(v) = app.active_view() {
                let _ = v.load_url(&format!("chrome-extension://{EXT_ID}/options.html"));
            }
        }
        268 => {
            page_eval(app, "ext-disabled-page-refused-in-a-tab", "`${location.href}`", |r| {
                // Refused: the page stays, or Chromium shows its own error
                // page (it also blocks a disabled extension's pages).
                check(
                    "ext-disabled-page-refused-in-a-tab",
                    r.starts_with("http://127.0.0.1:") || r.starts_with("chrome-error:"),
                    &r,
                );
            });
            overlay_click(app, "#x-list [data-ctl=\"switch\"]");
        }
        269 => {
            ext_page_state_check(app, "ext-page-switch-turns-it-on", true);
            overlay_eval(app, "ext-page-row-on", EXT_ROW_JS, |r| {
                check(
                    "ext-page-row-on",
                    field(&r, "on") == "true" && field(&r, "options") == "true" && field(&r, "focus") == "switch",
                    &r,
                );
            });
            ui_eval(app, "ext-button-shown-again", "`${document.getElementById('ext-btn').hidden}`", |r| {
                check("ext-button-shown-again", r == "false", &r);
            });
            remember("tabs-before-options", app.win().tabs.len() as i64);
            overlay_click(app, "#x-list [data-ctl=\"options\"]");
        }
        270 => {
            check(
                "ext-options-open-in-a-new-tab",
                app.win().overlay.mode == Mode::Hidden
                    && app.win().tabs.len() as i64 == recall("tabs-before-options") + 1,
                format!(
                    "mode {:?}, tabs {} (were {})",
                    app.win().overlay.mode,
                    app.win().tabs.len(),
                    recall("tabs-before-options")
                ),
            );
            log(&format!("INFO the options tab's address: {}", active_url(app)));
            page_eval(app, "ext-options-page-loaded", "`${location.href}|${document.title}`", |r| {
                check(
                    "ext-options-page-loaded",
                    r == format!("chrome-extension://{EXT_ID}/options.html|XB Options"),
                    &r,
                );
            });
        }
        271 => {
            app.handle(UserEvent::Shortcut(here(app), Shortcut::CloseTab));
            // The tab under it tried the disabled extension's page and keeps
            // that address: give it a web page, for the popup's tabs.query.
            // (Loaded from Rust, as at step 267: no focus moves.)
            if let Some(v) = app.active_view() {
                let _ = v.load_url(&format!("http://127.0.0.1:{}/ext?n=9", recall("ext-port")));
            }
            // The strip's button: its list. Taser counts as in front
            // to step 278 whoever uses the desktop (`App::in_front`): the
            // list and the popup close only for what these steps do.
            app.foreground = Some(true);
            // The click waits: the closed tab's page takes the keyboard at
            // the end of this pass (WebView2 moves it asynchronously) and the
            // load's start dismisses the overlay; either landing after the
            // list opened closed it.
            let _ = app.win().ui.focus();
            ui_js(app, "setTimeout(() => document.getElementById('ext-btn').click(), 700)");
        }
        272 => {
            check(
                "ext-button-opens-its-list",
                app.win().overlay.mode == Mode::ExtActions,
                format!("mode {:?}", app.win().overlay.mode),
            );
            const JS: &str = "(() => { const b = document.querySelectorAll('#ext-actions button'); return `rows=${b.length};id=${b[0] && b[0].dataset.id};role=${b[0] && b[0].getAttribute('role')};name=${b[0] && b[0].textContent};focus=${document.activeElement === b[0]}`; })()";
            overlay_eval(app, "ext-list-has-the-popup", JS, |r| {
                check(
                    "ext-list-has-the-popup",
                    field(&r, "rows") == "1"
                        && field(&r, "id") == EXT_ID
                        && field(&r, "role") == "menuitem"
                        && field(&r, "name") == "XB Selftest"
                        && field(&r, "focus") == "true",
                    &r,
                );
            });
            overlay_click(app, "#ext-actions [data-id]");
        }
        273 => {
            log(&format!(
                "INFO step 273: Taser is the foreground window: {}",
                crate::native::is_foreground(&app.win().window)
            ));
            check(
                "ext-popup-opens",
                crate::popup::extension(app) == Some(EXT_ID)
                    && crate::popup::view(app).is_some()
                    && app.win().overlay.mode == Mode::Hidden,
                format!("popup {:?}, mode {:?}", crate::popup::extension(app), app.win().overlay.mode),
            );
            let want = active_url(app);
            // No host bridge: WebView2's settings for the popup say web
            // messages and host objects are off (a disabled postMessage
            // still exists and does not throw, so the page cannot tell),
            // and the page sees no host objects.
            let bridge = crate::popup::view(app).and_then(crate::native::host_bridge);
            const JS: &str = "`url=${document.body.dataset.url};id=${document.body.dataset.id};n=${document.body.dataset.n};href=${location.href};objects=${(() => { try { const w = window.chrome && window.chrome.webview; return !!(w && w.hostObjects && Object.keys(w.hostObjects).length); } catch (e) { return false; } })()};iw=${innerWidth};ih=${innerHeight};sw=${document.documentElement.scrollWidth};sh=${document.documentElement.scrollHeight};active=${navigator.userActivation.hasBeenActive}`";
            quiet_eval(crate::popup::view(app), "ext-popup-tabs-query", JS, move |r| {
                // WebView2's own tab for the active page, found by its
                // address: one tab, with WebView2's id.
                check(
                    "ext-popup-tabs-query",
                    want.starts_with("http")
                        && field(&r, "url") == want
                        && field(&r, "id") == "number"
                        && field(&r, "n") == "1"
                        && field(&r, "href") == format!("chrome-extension://{EXT_ID}/popup.html"),
                    format!("{r}, want {want}"),
                );
                check(
                    "ext-popup-has-no-web-messages",
                    bridge == Some((false, false)) && field(&r, "objects") == "false",
                    format!("web messages and host objects {bridge:?}, {r}"),
                );
                // Sized to its page (one short line), as Chrome sizes it:
                // all of it shows, and no empty box is left around it.
                let (iw, ih, sw, sh) = (num(&r, "iw"), num(&r, "ih"), num(&r, "sw"), num(&r, "sh"));
                check(
                    "ext-popup-sized-to-its-page",
                    iw >= crate::popup::MIN_W
                        && ih >= crate::popup::MIN_H
                        && iw < crate::popup::POPUP_W
                        && ih < 100.0
                        && sw <= iw
                        && sh <= ih,
                    format!("viewport {iw}x{ih}, content {sw}x{sh}"),
                );
                // Nobody has clicked in the popup: measuring it over and over
                // must not count as that.
                check("ext-popup-measured-without-a-gesture", field(&r, "active") == "false", &r);
            });
            // The strip's button still holds the UI's focus from its click
            // (step 271): let it go, so only the popup's close can give it
            // back (step 274).
            ui_js(app, "document.activeElement && document.activeElement.blur()");
            if let Some(v) = crate::popup::view(app) {
                log(&format!("INFO the popup's address: {}", v.url().unwrap_or_default()));
                let _ = v.evaluate_script("window.close()");
            }
        }
        274 => {
            check("ext-popup-closes-on-window-close", crate::popup::view(app).is_none(), "still open");
            // The focus goes back to the button the popup hangs from, as
            // a menu button's does. (The UI document has the focus only
            // while Taser really is in front.)
            let front = crate::native::is_foreground(&app.win().window);
            ui_eval(
                app,
                "ext-popup-close-focuses-its-button",
                "`el=${document.activeElement && document.activeElement.id};focus=${document.hasFocus()}`",
                move |r| {
                    check(
                        "ext-popup-close-focuses-its-button",
                        field(&r, "el") == "ext-btn" && (!front || field(&r, "focus") == "true"),
                        format!("{r}, Taser in front {front}"),
                    );
                },
            );
            // A tab switch closes it.
            crate::ext_ui::on_command(app, crate::ext_ui::ExtCmd::Actions(1100));
            crate::ext_ui::on_command(app, crate::ext_ui::ExtCmd::Popup(EXT_ID.into()));
            crate::ext_ui::on_command(app, crate::ext_ui::ExtCmd::OpenPopup);
            let opened = crate::popup::view(app).is_some();
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NewTab));
            check(
                "ext-popup-closes-on-tab-switch",
                opened && crate::popup::view(app).is_none(),
                format!("opened {opened}"),
            );
            app.handle(UserEvent::Shortcut(here(app), Shortcut::CloseTab));
        }
        275 => {
            // Open again (a step after the tab close: the page's focus has
            // arrived), with a frame added once its page is parsed. The
            // frame is added only now, so the checks before do not depend
            // on it.
            crate::ext_ui::on_command(app, crate::ext_ui::ExtCmd::Actions(1100));
            crate::ext_ui::on_command(app, crate::ext_ui::ExtCmd::Popup(EXT_ID.into()));
            crate::ext_ui::on_command(app, crate::ext_ui::ExtCmd::OpenPopup);
            remember("ext-launches-refused", i64::from(crate::native::POPUP_LAUNCHES_REFUSED.load(Ordering::Relaxed)));
            remember("ext-launched", launched().len() as i64);
            if let Some(v) = crate::popup::view(app) {
                let _ = v.evaluate_script(EXT_FRAME_ADD_JS);
            }
        }
        276 => {
            log(&format!(
                "INFO step 276: Taser is the foreground window: {}",
                crate::native::is_foreground(&app.win().window)
            ));
            eval(crate::popup::view(app), "ext-popup-frame-has-its-link", EXT_FRAME_JS, |r| {
                check(
                    "ext-popup-frame-has-its-link",
                    field(&r, "frame") == "true"
                        && field(&r, "link") == "true"
                        && num(&r, "w") > 0.0
                        && num(&r, "h") > 0.0,
                    &r,
                );
            });
            // A click on the frame's mail link (CDP input into the popup's
            // page, a user gesture there; nothing reaches the desktop).
            if let Some(v) = crate::popup::view(app) {
                cdp_click(v, 10.0, 10.0);
            }
        }
        277 => {
            // The frame's mail link: nothing started, nothing asked, the
            // popup still open. (Whether WebView2 raised its launch event
            // for the frame is only logged: a CDP click did not make it.)
            let refused = i64::from(crate::native::POPUP_LAUNCHES_REFUSED.load(Ordering::Relaxed))
                - recall("ext-launches-refused");
            log(&format!("INFO the popup's launch handler refused {refused} launch(es)"));
            let waits = app.policy.launch.pending(std::time::Instant::now()).is_some();
            let open = crate::popup::view(app).is_some();
            check(
                "ext-popup-frame-launch-refused",
                open && !waits
                    && app.win().overlay.mode == Mode::Hidden
                    && launched().len() as i64 == recall("ext-launched"),
                format!(
                    "refused {refused}, waits {waits}, mode {:?}, launched {:?}, popup open {open}",
                    app.win().overlay.mode,
                    launched()
                ),
            );
            // Do its scripts still run after the frame's attempt? (Logged
            // only: says whether a refused launch holds up ExecuteScript.)
            if let Some(v) = crate::popup::view(app) {
                let _ = v.evaluate_script_with_callback("`${location.href}|${document.querySelector('iframe') && document.querySelector('iframe').contentWindow.location.href}`", |r| {
                    log(&format!("INFO the popup's scripts after the frame's launch: {r:?}"));
                });
            }
            // A window move closes it.
            remember("ext-popup-reopened", i64::from(open));
            if let Ok(p) = app.win().window.outer_position() {
                remember("ext-win-x", i64::from(p.x));
                remember("ext-win-y", i64::from(p.y));
                app.win().window.set_outer_position(tao::dpi::PhysicalPosition::new(p.x + 40, p.y + 30));
            }
        }
        278 => {
            check(
                "ext-popup-closes-on-window-move",
                recall("ext-popup-reopened") == 1 && crate::popup::view(app).is_none(),
                format!("reopened {}, maximized {}", recall("ext-popup-reopened"), app.win().window.is_maximized()),
            );
            app.win().window.set_outer_position(tao::dpi::PhysicalPosition::new(
                recall("ext-win-x") as i32,
                recall("ext-win-y") as i32,
            ));
            app.foreground = None;
            // Its page in a tab in the background: removal closes it.
            let _ =
                app.open_tab(&format!("chrome-extension://{EXT_ID}/options.html"), crate::tabs::Placement::End, false);
            remember("tabs-before-remove", app.win().tabs.len() as i64);
            // Removal, from the page: asked first.
            crate::ext_ui::open(app);
            overlay_click(app, "#x-list [data-ctl=\"remove\"]");
        }
        279 => {
            const ASK_JS: &str = "(() => { const no = document.querySelector('#x-list [data-ctl=\"no\"]'); return `ask=${!!no};text=${no ? no.parentElement.textContent : ''};focus=${document.activeElement.dataset.ctl}`; })()";
            overlay_eval(app, "ext-remove-asks-first", ASK_JS, |r| {
                check(
                    "ext-remove-asks-first",
                    field(&r, "ask") == "true"
                        && field(&r, "text").contains("Remove XB Selftest? The extension's settings are deleted too.")
                        && field(&r, "focus") == "no",
                    &r,
                );
            });
            overlay_js(app, &key_js("Escape"));
            overlay_eval(app, "ext-remove-esc-backs-out", ASK_JS, |r| {
                check("ext-remove-esc-backs-out", field(&r, "ask") == "false" && field(&r, "focus") == "remove", &r);
            });
            overlay_click(app, "#x-list [data-ctl=\"remove\"]");
            overlay_click(app, "#x-list [data-ctl=\"yes\"]");
        }
        280 => {
            // (e) Gone from the list, the file, WebView2 and the disk.
            let listed = app.extensions.list().iter().any(|l| l.id == EXT_ID)
                || app.extensions.records().iter().any(|e| e.id == EXT_ID);
            crate::store::flush(Duration::from_secs(2));
            let now = read_text(&dir().join("profile").join(crate::extensions::FILE));
            let folder = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(EXT_ID));
            check(
                "ext-removed-from-the-list-file-and-disk",
                app.win().overlay.mode == Mode::Extensions
                    && !listed
                    && now.contains("\"items\":[]")
                    && !folder.exists()
                    && crate::ext_ui::allowed().is_empty(),
                format!(
                    "mode {:?}, listed {listed}, file {now}, folder {}, allowed {:?}",
                    app.win().overlay.mode,
                    folder.exists(),
                    crate::ext_ui::allowed()
                ),
            );
            const GONE_JS: &str = "`rows=${document.querySelectorAll('#x-list li').length};empty=${!document.getElementById('x-empty').hidden};status=${document.getElementById('x-status').textContent}`";
            overlay_eval(app, "ext-page-says-removed", GONE_JS, |r| {
                check(
                    "ext-page-says-removed",
                    field(&r, "rows") == "0"
                        && field(&r, "empty") == "true"
                        && field(&r, "status") == "XB Selftest removed.",
                    &r,
                );
            });
            let of_it = (0..app.win().tabs.len())
                .filter_map(|i| app.win().tabs.nth(i))
                .filter_map(|t| app.win().tabs.get(t))
                .filter(|t| t.url.contains(EXT_ID) || t.page_url.contains(EXT_ID))
                .count();
            check(
                "ext-remove-closes-its-pages",
                of_it == 0 && app.win().tabs.len() as i64 == recall("tabs-before-remove") - 1,
                format!(
                    "{of_it} tab(s) with its pages, {} tabs (were {})",
                    app.win().tabs.len(),
                    recall("tabs-before-remove")
                ),
            );
            ui_eval(app, "ext-button-hidden-after-remove", "`${document.getElementById('ext-btn').hidden}`", |r| {
                check("ext-button-hidden-after-remove", r == "true", &r);
            });
            if let Some(v) = app.active_view() {
                crate::native::list_extensions(v, |r| {
                    let ids = r.map(|all| all.into_iter().map(|e| e.id).collect::<Vec<_>>());
                    check(
                        "ext-removed-from-webview2",
                        ids.as_ref().is_ok_and(|ids| !ids.iter().any(|i| i == EXT_ID)),
                        format!("{ids:?}"),
                    );
                });
            } else {
                check("ext-removed-from-webview2", false, "no content view");
            }
            // Typed, its address is refused, not searched.
            let before = active_url(app);
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate(format!("chrome-extension://{EXT_ID}/options.html")),
            ));
            check(
                "ext-typed-address-of-a-removed-extension-refused",
                active_url(app) == before,
                format!("{} (was {before})", active_url(app)),
            );
            // Neither the strip nor the overlay may load an extension's
            // page, not even the built-in PDF viewer's, which their profile
            // has. (Last: a failure would leave them without their page.)
            let to = format!("chrome-extension://{}/index.html", crate::extensions::BUILTIN[1]);
            let _ = app.win().ui.load_url(&to);
            if let Some(v) = app.win().overlay.view() {
                let _ = v.load_url(&to);
            }
        }
        281 => {
            ui_eval(app, "ext-page-refused-in-the-ui", "`${location.href}`", |r| {
                check("ext-page-refused-in-the-ui", r.starts_with("http://xb.ui/"), &r);
            });
            overlay_eval(app, "ext-page-refused-in-the-overlay", "`${location.href}`", |r| {
                check("ext-page-refused-in-the-overlay", r.starts_with("http://xb.ui/"), &r);
            });
            // An extension WebView2 has but Taser did not install (as
            // after extensions.json is lost): put straight into WebView2.
            let folder = dir().join("unknown-ext");
            let _ = std::fs::remove_dir_all(&folder);
            let _ = write_test_extension(&folder, "1.2", false);
            UNKNOWN_ADDED.store(false, Ordering::SeqCst);
            if let Some(v) = app.active_view() {
                crate::native::add_extension(v, &folder, |r| {
                    log(&format!("INFO the unknown extension added: {:?}", r.map(|i| i.id)));
                    UNKNOWN_ADDED.store(true, Ordering::SeqCst);
                });
            } else {
                UNKNOWN_ADDED.store(true, Ordering::SeqCst);
            }
        }
        282 => {
            // The keyboard in the strip, as when the menu is used. (The
            // typed address at 280 closed the page with the keyboard still
            // in the hidden overlay.)
            let _ = app.win().ui.focus();
            // The start's reconcile, as WebView2 lists it.
            let proxy = app.proxy().clone();
            if let Some(v) = app.active_view() {
                crate::native::list_extensions(v, move |r| {
                    let _ = proxy.send_event(UserEvent::Extension(crate::extensions::Event::Listed(r)));
                });
            }
        }
        283 => {
            let l = app.extensions.list().into_iter().find(|l| l.id == EXT_ID);
            let recorded = app.extensions.records().iter().any(|e| e.id == EXT_ID);
            check(
                "ext-unknown-turned-off-by-the-reconcile",
                l.as_ref().is_some_and(|l| l.source.is_none() && !l.enabled && l.installed)
                    && !recorded
                    && crate::ext_ui::allowed().is_empty(),
                format!(
                    "listed {:?}, recorded {recorded}, allowed {:?}",
                    l.map(|l| (l.source, l.enabled, l.installed)),
                    crate::ext_ui::allowed()
                ),
            );
            crate::ext_ui::open(app);
        }
        284 => {
            overlay_eval(app, "ext-unknown-listed-and-marked", EXT_ROW_JS, |r| {
                check(
                    "ext-unknown-listed-and-marked",
                    field(&r, "rows") == "1"
                        && field(&r, "id") == EXT_ID
                        && field(&r, "text").contains("Installed outside Taser")
                        && field(&r, "on") == "false"
                        && field(&r, "options") == "false",
                    &r,
                );
            });
            overlay_click(app, "#x-list [data-ctl=\"switch\"]");
        }
        285 => {
            // On, and so allowed, but still not recorded (v0.3 task 5B).
            let on = app.extensions.list().iter().any(|l| l.id == EXT_ID && l.enabled);
            let recorded = app.extensions.records().iter().any(|e| e.id == EXT_ID);
            check(
                "ext-unknown-turned-on-not-recorded",
                on && !recorded && crate::ext_ui::allowed() == [EXT_ID] && app.win().overlay.mode == Mode::Extensions,
                format!(
                    "on {on}, recorded {recorded}, allowed {:?}, mode {:?}",
                    crate::ext_ui::allowed(),
                    app.win().overlay.mode
                ),
            );
            overlay_click(app, "#x-list [data-ctl=\"remove\"]");
            overlay_click(app, "#x-list [data-ctl=\"yes\"]");
        }
        286 => {
            let listed = app.extensions.list().iter().any(|l| l.id == EXT_ID);
            check(
                "ext-unknown-removed",
                !listed && crate::ext_ui::allowed().is_empty() && app.win().overlay.mode == Mode::Extensions,
                format!("listed {listed}, allowed {:?}, mode {:?}", crate::ext_ui::allowed(), app.win().overlay.mode),
            );
            overlay_eval(
                app,
                "ext-unknown-page-says-removed",
                "`rows=${document.querySelectorAll('#x-list li').length};status=${document.getElementById('x-status').textContent}`",
                |r| {
                    check(
                        "ext-unknown-page-says-removed",
                        field(&r, "rows") == "0" && field(&r, "status") == "XB Selftest removed.",
                        &r,
                    );
                },
            );
            if let Some(v) = app.active_view() {
                crate::native::list_extensions(v, |r| {
                    let ids = r.map(|all| all.into_iter().map(|e| e.id).collect::<Vec<_>>());
                    check(
                        "ext-unknown-removed-from-webview2",
                        ids.as_ref().is_ok_and(|ids| !ids.iter().any(|i| i == EXT_ID)),
                        format!("{ids:?}"),
                    );
                });
            } else {
                check("ext-unknown-removed-from-webview2", false, "no content view");
            }
        }
        287 => {
            // The Extensions page is still open from the last steps; the
            // keys go back to the strip.
            crate::overlay::close(app);
            app.focus_after_switch();
            // First-run uBOL, against the fake store (`firstrun::fake`). The
            // planted file has no state (pending), and this start's try,
            // after the reconcile, was answered offline.
            use crate::firstrun::{FailureKind, Run, State, fake};
            crate::store::flush(Duration::from_secs(2));
            let file = read_text(&dir().join("profile").join(crate::extensions::FILE));
            let (state, run) = (app.extensions.first_run_ubol(), app.extensions.first_run.run);
            check(
                "firstrun-offline-leaves-pending",
                fake::starts() == 1
                    && state == State::Pending
                    && run == Run::Over
                    && file.contains(r#""first_run_ubol":"pending""#),
                format!("starts {}, {state:?}, {run:?}, file {file}", fake::starts()),
            );
            crate::firstrun::on_reconcile_done(app);
            check(
                "firstrun-no-second-try-in-the-same-start",
                fake::starts() == 1,
                format!("starts {}", fake::starts()),
            );
            // The next start: busy, then the one more try succeeds.
            fake::next_start(app);
            fake::plan(Err(FailureKind::Busy));
            fake::plan(Ok("2026.1116.1650".into()));
            crate::firstrun::on_reconcile_done(app);
        }
        288 => {
            use crate::firstrun::{Run, State, fake};
            let (state, run) = (app.extensions.first_run_ubol(), app.extensions.first_run.run);
            check(
                "firstrun-busy-waits-for-the-next-install",
                fake::starts() == 2 && state == State::Pending && run == Run::AfterBusy,
                format!("starts {}, {state:?}, {run:?}", fake::starts()),
            );
            // Another store install finishes.
            fake::send(app, EXT_ID, Ok("1.0".into()));
        }
        289 => {
            use crate::firstrun::{Run, State, fake};
            let profile = dir().join("profile");
            crate::store::flush(Duration::from_secs(2));
            let file = read_text(&profile.join(crate::extensions::FILE));
            let (state, run) = (app.extensions.first_run_ubol(), app.extensions.first_run.run);
            check(
                "firstrun-busy-tries-once-more-and-writes-done",
                fake::starts() == 3
                    && state == State::Done
                    && run == Run::Over
                    && file.contains(r#""first_run_ubol":"done""#),
                format!("starts {}, {state:?}, {run:?}, file {file}", fake::starts()),
            );
            let back = crate::store::Store::<crate::extensions::ExtFile>::new(&profile).load().value.first_run_ubol;
            check("firstrun-done-is-read-back", back == State::Done, format!("{back:?}"));
            fake::next_start(app);
            crate::firstrun::on_reconcile_done(app);
            check("firstrun-done-does-not-download-again", fake::starts() == 3, format!("starts {}", fake::starts()));
            // The user removes it (WebView2 answers: not installed).
            remember("ext-op", crate::extensions::remove(app, crate::firstrun::UBOL_ID) as i64);
        }
        290 => {
            use crate::firstrun::{Run, State, UBOL_ID, fake};
            let outcome = ext_outcome(app, "ext-op");
            crate::store::flush(Duration::from_secs(2));
            let file = read_text(&dir().join("profile").join(crate::extensions::FILE));
            let state = app.extensions.first_run_ubol();
            check(
                "firstrun-removal-makes-it-user-removed",
                outcome == Some(Ok(UBOL_ID.to_string()))
                    && state == State::UserRemoved
                    && file.contains(r#""first_run_ubol":"user_removed""#),
                format!("outcome {outcome:?}, {state:?}, file {file}"),
            );
            fake::next_start(app);
            fake::plan(Ok("2026.1116.1650".into()));
            crate::firstrun::on_reconcile_done(app);
            crate::firstrun::on_view_created(app);
            crate::firstrun::on_install_result(app, EXT_ID, Ok("1.0".into()));
            let run = app.extensions.first_run.run;
            check(
                "firstrun-user-removed-never-reinstalls",
                fake::starts() == 3 && run == Run::NotYet && app.extensions.first_run_ubol() == State::UserRemoved,
                format!("starts {}, {run:?}", fake::starts()),
            );
            // Setup's box cleared (`first_run_ublock` off): a profile still
            // pending downloads nothing and stays pending.
            app.extensions.set_first_run_ubol(State::Pending);
            app.settings.value.first_run_ublock = false;
            fake::next_start(app);
            crate::firstrun::on_reconcile_done(app);
            crate::firstrun::on_view_created(app);
            let (state, run) = (app.extensions.first_run_ubol(), app.extensions.first_run.run);
            check(
                "firstrun-setup-said-no-installs-nothing",
                fake::starts() == 3 && run == Run::NotYet && state == State::Pending,
                format!("starts {}, {state:?}, {run:?}", fake::starts()),
            );
            app.settings.value.first_run_ublock = true;
            app.extensions.set_first_run_ubol(State::UserRemoved);
            // Loaded before the extension is added below: with Global Privacy
            // Control on, adding one cancels a page load still in flight.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.com/".into())));
        }
        291 => {
            // The extension back, for the remove question below.
            let again = dir().join("profile").join(crate::extensions::DIR).join(EXT_ID).join("2.0");
            match write_test_extension(&again, "2.0", false) {
                Ok(()) => {
                    remember("ext-op", crate::extensions::add(app, &again, crate::extensions::Source::Unpacked) as i64)
                }
                Err(e) => check("ext-test-extension-written", false, e),
            }
        }
        292 => {
            // Not a store detail page: no store button.
            eval(
                Some(&app.win().ui),
                "store-button-off-elsewhere",
                "String(document.getElementById('ext-store').hidden)",
                |r| {
                    check("store-button-off-elsewhere", r == "true", r);
                },
            );
            // Another site's page goes to the sentinel itself: cancelled, never asked.
            let to = crate::cws::sentinel_url(crate::cws::Action::Install, EXT_ID);
            page_js(app, &format!("location.href = '{to}'"));
        }
        293 => {
            let id = app.win().tabs.active().unwrap();
            let loading = app.win().tabs.get(id).is_some_and(|t| t.loading);
            check(
                "store-sentinel-from-another-page-is-refused",
                app.win().overlay.mode != Mode::Store
                    && app.webstore.busy_with().is_none()
                    && !loading
                    && active_url(app).starts_with("https://example.com/"),
                format!(
                    "{:?}, job {:?}, loading {loading}, url {}",
                    app.win().overlay.mode,
                    app.webstore.busy_with(),
                    active_url(app)
                ),
            );
            // The question itself, as the button on a detail page opens it.
            crate::webstore::on_store_button(app, id, crate::cws::Action::Remove, EXT_ID);
        }
        294 => {
            log(&format!(
                "INFO step 294: Taser is the foreground window: {}; extension added again: {:?}",
                crate::native::is_foreground(&app.win().window),
                ext_outcome(app, "ext-op")
            ));
            let shown = app.win().overlay.view().is_some_and(visible);
            check(
                "store-question-opens",
                app.win().overlay.mode == Mode::Store && shown && app.webstore.busy_with() == Some(EXT_ID),
                format!("{:?}, visible {shown}, job {:?}", app.win().overlay.mode, app.webstore.busy_with()),
            );
            eval(app.win().overlay.view(), "store-question-shows-the-removal", STORE_ASK_JS, |r| {
                check(
                    "store-question-shows-the-removal",
                    field(&r, "hidden") == "false"
                        && field(&r, "launch") == "true"
                        && field(&r, "title") == "Remove this extension?"
                        && field(&r, "yes") == "Remove"
                        && field(&r, "meta").contains(EXT_ID)
                        && field(&r, "perms") == "true"
                        && field(&r, "focus") == "x-no",
                    r,
                );
            });
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Store(crate::webstore::StoreCmd::No)));
        }
        295 => {
            check(
                "store-question-no-closes",
                overlay_closed(app) && app.webstore.busy_with().is_none(),
                format!("{:?}, job {:?}", app.win().overlay.mode, app.webstore.busy_with()),
            );
        }
        296 => {
            // Store updates (task 5B), against the fake store
            // (`webstore::fake`): a fresh self-signed key, its packages at
            // 1.0 to 1.4, the 1.0 one behind the store URL and the others at
            // their own addresses. All want storage; 1.3 and 1.5 also want a
            // site.
            use crate::crx::testpkg::{TestKey, crx, stored, zip};
            use crate::webstore::fake;
            fake::clear();
            let key = TestKey::rsa();
            let id = key.id();
            let mut sums = Vec::new();
            for v in ["1.0", "1.1", "1.2", "1.3", "1.4", "1.5"] {
                let hosts =
                    if v == "1.3" || v == "1.5" { r#","host_permissions":["https://example.com/*"]"# } else { "" };
                let manifest = format!(
                    r#"{{"manifest_version":3,"name":"XB Update","version":"{v}","permissions":["storage"]{hosts}}}"#
                );
                let body = crx(&zip(&[stored("manifest.json", manifest.as_bytes())]), &[&key]);
                let hex: String =
                    crate::crx::sha256(&[&body]).unwrap_or_default().iter().map(|b| format!("{b:02x}")).collect();
                sums.push((v.to_owned(), hex, body.len()));
                if v == "1.0" {
                    fake::serve(&format!("{STORE_URL}?response=redirect"), 200, body.clone());
                }
                fake::serve(&update_codebase(v), 200, body);
            }
            UPDATES.with(|u| *u.borrow_mut() = Some((id.clone(), sums)));
            crate::webstore::install_from_store(app, &id, false);
        }
        297 => {
            let id = update_id();
            let rec = app
                .extensions
                .records()
                .iter()
                .find(|e| e.id == id)
                .map(|e| (e.version.clone(), e.source, e.dir.clone()));
            check(
                "update-fixture-installed-from-the-fake-store",
                rec.as_ref()
                    .is_some_and(|(v, s, d)| v == "1.0" && *s == crate::extensions::Source::Cws && d.ends_with("1.0"))
                    && app.win().overlay.mode != Mode::Store
                    && app.webstore.busy_with().is_none(),
                format!("record {rec:?}, {:?}, asked {:?}", app.win().overlay.mode, crate::webstore::fake::asked()),
            );
            remember("ext-op", crate::extensions::set_enabled(app, &id, false) as i64);
        }
        298 => {
            let id = update_id();
            let outcome = ext_outcome(app, "ext-op");
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| e.enabled);
            check(
                "update-fixture-turned-off",
                outcome == Some(Ok(id.clone())) && rec == Some(false),
                format!("outcome {outcome:?}, enabled {rec:?}"),
            );
            // An extension that is off is not checked at all.
            remember("upd-asked", crate::webstore::fake::asked().len() as i64);
            serve_update_check(&id, "1.1", None);
            crate::webstore::check_updates(app);
        }
        299 => {
            let id = update_id();
            let asked = crate::webstore::fake::asked();
            let new = &asked[(recall("upd-asked") as usize).min(asked.len())..];
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| (e.version.clone(), e.enabled));
            check(
                "update-leaves-an-extension-that-is-off-alone",
                new.is_empty() && rec == Some(("1.0".into(), false)) && app.webstore.busy_with().is_none(),
                format!("asked {new:?}, record {rec:?}, job {:?}", app.webstore.busy_with()),
            );
            remember("ext-op", crate::extensions::set_enabled(app, &id, true) as i64);
        }
        300 => {
            let id = update_id();
            let outcome = ext_outcome(app, "ext-op");
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| e.enabled);
            let listed = app.extensions.list().iter().find(|l| l.id == id).map(|l| l.enabled);
            check(
                "update-fixture-turned-on",
                outcome == Some(Ok(id.clone())) && rec == Some(true) && listed == Some(true),
                format!("outcome {outcome:?}, enabled {rec:?}, listed {listed:?}"),
            );
            serve_update_check(&id, "1.1", None);
            // An install error nobody saw, for the page to show under its
            // row; then the check, from the page's button.
            if let Some(e) = crate::webstore::LastError::new(&id, EXT_LAST_ERROR, crate::history::now_secs()) {
                app.extensions.set_last_error(e);
            }
            // Taser counts as in front from here to step 304 whoever
            // uses the desktop (`App::in_front`): the page stays open for
            // its button.
            app.foreground = Some(true);
            crate::ext_ui::open(app);
            overlay_click(app, "#x-check");
        }
        301 => {
            // A newer version: fetched from its address, in without a
            // question, and still on.
            let id = update_id();
            let asked = crate::webstore::fake::asked();
            let rec = app
                .extensions
                .records()
                .iter()
                .find(|e| e.id == id)
                .map(|e| (e.version.clone(), e.enabled, e.dir.ends_with("1.1")));
            check(
                "update-newer-version-goes-in-silently",
                rec.as_ref().is_some_and(|(v, on, d)| v == "1.1" && *on && *d)
                    && asked.iter().any(|u| *u == update_codebase("1.1"))
                    && app.win().overlay.mode != Mode::Store
                    && app.webstore.busy_with().is_none(),
                format!(
                    "record {rec:?}, {:?}, job {:?}, asked {asked:?}",
                    app.win().overlay.mode,
                    app.webstore.busy_with()
                ),
            );
            // The page's button started that check, and the page says how
            // it ended; the last error was under its row, and is seen. (The
            // row's own paragraph, not its state's inside the buttons; the
            // status's ';' comes back as '|', as `field` splits on ';'.)
            overlay_eval(app, "ext-page-check-button-checks-updates", &CHECK_PAGE_JS.replace("__ID__", &id), |r| {
                check(
                    "ext-page-check-button-checks-updates",
                    field(&r, "title") == "Extensions"
                        && field(&r, "status") == "1 update found| installing one at a time."
                        && field(&r, "button") == "false",
                    &r,
                );
                check(
                    "ext-page-shows-the-last-error-under-its-row",
                    field(&r, "row") == format!("Last error: {EXT_LAST_ERROR}") && field(&r, "top") == "true",
                    &r,
                );
            });
            // One for an id not in the list: on top of the page. Both are
            // gone from the file once shown.
            const OTHER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
            if let Some(e) = crate::webstore::LastError::new(OTHER, EXT_LAST_ERROR, crate::history::now_secs()) {
                app.extensions.set_last_error(e);
            }
            crate::ext_ui::on_changed(app);
            let cleared = app.extensions.last_error().is_none();
            overlay_eval(
                app,
                "ext-page-shows-an-unlisted-last-error-on-top",
                "`top=${document.getElementById('x-error').textContent};hidden=${document.getElementById('x-error').hidden}`",
                move |r| {
                    check(
                        "ext-page-shows-an-unlisted-last-error-on-top",
                        cleared
                            && field(&r, "top") == format!("Last error ({OTHER}): {EXT_LAST_ERROR}")
                            && field(&r, "hidden") == "false",
                        format!("{r}, cleared {cleared}"),
                    );
                },
            );
            crate::overlay::close(app);
            app.focus_after_switch();
            // The same version offered again: nothing to fetch.
            remember("upd-asked", asked.len() as i64);
            serve_update_check(&id, "1.1", None);
            crate::webstore::check_updates(app);
        }
        302 => {
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            check(
                "update-deletes-the-old-version-folder",
                !home.join("1.0").exists() && home.join("1.1").join("manifest.json").is_file(),
                format!("1.0 {}, 1.1 {}", home.join("1.0").exists(), home.join("1.1").exists()),
            );
            let asked = crate::webstore::fake::asked();
            let new = &asked[(recall("upd-asked") as usize).min(asked.len())..];
            check(
                "update-same-version-fetches-nothing",
                new.len() == 1 && new[0].contains("response=updatecheck") && app.webstore.busy_with().is_none(),
                format!("asked {new:?}, job {:?}", app.webstore.busy_with()),
            );
            // A download that is not the one the check named.
            serve_update_check(&id, "1.2", Some(&"00".repeat(32)));
            crate::webstore::check_updates(app);
        }
        303 => {
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| e.version.clone());
            let asked = crate::webstore::fake::asked();
            check(
                "update-hash-mismatch-changes-nothing",
                rec.as_deref() == Some("1.1")
                    && asked.iter().any(|u| *u == update_codebase("1.2"))
                    && !home.join("1.2").exists()
                    && app.win().overlay.mode != Mode::Store
                    && app.webstore.busy_with().is_none(),
                format!(
                    "record {rec:?}, 1.2 {}, {:?}, asked {asked:?}",
                    home.join("1.2").exists(),
                    app.win().overlay.mode
                ),
            );
            // The same broken version offered again: not fetched again.
            remember("upd-asked", asked.len() as i64);
            serve_update_check(&id, "1.2", Some(&"00".repeat(32)));
            crate::webstore::check_updates(app);
        }
        304 => {
            let asked = crate::webstore::fake::asked();
            let new = &asked[(recall("upd-asked") as usize).min(asked.len())..];
            check(
                "update-failed-version-is-not-fetched-again",
                new.len() == 1 && new[0].contains("response=updatecheck") && app.webstore.busy_with().is_none(),
                format!("asked {new:?}, job {:?}", app.webstore.busy_with()),
            );
            // A version that wants more, while the menu is open: no
            // question over it. Taser still counts as in front, to
            // step 308 (`App::in_front`), so the menu does not close itself
            // either.
            app.foreground = Some(true);
            let sc = press(app, vk::F, ALT);
            log(&format!(
                "INFO step 304: Taser is really the foreground window: {}; Alt+F {sc:?}",
                crate::native::is_foreground(&app.win().window)
            ));
            serve_update_check(&update_id(), "1.3", None);
            crate::webstore::check_updates(app);
        }
        305 => {
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| e.version.clone());
            let asked = crate::webstore::fake::asked();
            check(
                "update-does-not-ask-over-the-menu",
                app.win().overlay.mode == Mode::Menu
                    && app.webstore.busy_with().is_none()
                    && rec.as_deref() == Some("1.1")
                    && asked.iter().any(|u| *u == update_codebase("1.3"))
                    && !home.join("1.3").exists(),
                format!(
                    "{:?}, job {:?}, record {rec:?}, 1.3 {}, asked {asked:?}",
                    app.win().overlay.mode,
                    app.webstore.busy_with(),
                    home.join("1.3").exists()
                ),
            );
            overlay_js(app, &key_js("Escape"));
        }
        306 => {
            check("update-menu-closes", overlay_closed(app), format!("{:?}", app.win().overlay.mode));
            // In front (step 304), nothing else on screen: it asks.
            serve_update_check(&update_id(), "1.3", None);
            crate::webstore::check_updates(app);
        }
        307 => {
            let id = update_id();
            let shown = app.win().overlay.view().is_some_and(visible);
            check(
                "update-with-new-permissions-asks",
                app.win().overlay.mode == Mode::Store && shown && app.webstore.busy_with() == Some(id.as_str()),
                format!("{:?}, visible {shown}, job {:?}", app.win().overlay.mode, app.webstore.busy_with()),
            );
            // Only the site is new: storage was there before.
            eval(app.win().overlay.view(), "update-question-lists-only-new-permissions", STORE_ASK_JS, move |r| {
                check(
                    "update-question-lists-only-new-permissions",
                    field(&r, "hidden") == "false"
                        && field(&r, "title") == "Update this extension?"
                        && field(&r, "yes") == "Update"
                        && field(&r, "meta").contains("Version 1.3")
                        && field(&r, "meta").contains(&id)
                        && field(&r, "note") == "The new version asks for these new permissions:"
                        && field(&r, "perms") == "false"
                        && field(&r, "items") == "1"
                        && field(&r, "list").contains("example.com"),
                    r,
                );
            });
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Store(crate::webstore::StoreCmd::No)));
        }
        308 => {
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| (e.version.clone(), e.enabled));
            check(
                "update-question-no-keeps-the-old-version",
                overlay_closed(app)
                    && app.webstore.busy_with().is_none()
                    && rec == Some(("1.1".into(), true))
                    && !home.join("1.3").exists(),
                format!(
                    "{:?}, job {:?}, record {rec:?}, 1.3 {}",
                    app.win().overlay.mode,
                    app.webstore.busy_with(),
                    home.join("1.3").exists()
                ),
            );
            // The same version with Taser in the background: fetched,
            // but no question, and the job ends.
            app.foreground = Some(false);
            let asked = crate::webstore::fake::asked();
            remember("upd-asked", asked.iter().filter(|u| **u == update_codebase("1.3")).count() as i64);
            serve_update_check(&id, "1.3", None);
            crate::webstore::check_updates(app);
        }
        309 => {
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| e.version.clone());
            let fetched =
                crate::webstore::fake::asked().iter().filter(|u| **u == update_codebase("1.3")).count() as i64;
            check(
                "update-does-not-ask-in-the-background",
                overlay_closed(app)
                    && app.webstore.busy_with().is_none()
                    && rec.as_deref() == Some("1.1")
                    && fetched > recall("upd-asked")
                    && !home.join("1.3").exists(),
                format!(
                    "{:?}, job {:?}, record {rec:?}, 1.3 fetched {fetched} times, 1.3 {}",
                    app.win().overlay.mode,
                    app.webstore.busy_with(),
                    home.join("1.3").exists()
                ),
            );
            app.foreground = None;
            // An update found while the remove question is open waits for it.
            // Step 310's gate waits for the store to be asked after this.
            remember("upd-asked", crate::webstore::fake::asked().len() as i64);
            let tab = app.win().tabs.active().unwrap();
            crate::webstore::on_store_button(app, tab, crate::cws::Action::Remove, &id);
            serve_update_check(&id, "1.4", None);
            crate::webstore::check_updates(app);
        }
        310 => {
            let id = update_id();
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| e.version.clone());
            let asked = crate::webstore::fake::asked();
            check(
                "update-waits-for-the-open-question",
                app.win().overlay.mode == Mode::Store
                    && app.webstore.busy_with() == Some(id.as_str())
                    && rec.as_deref() == Some("1.1")
                    && !asked.iter().any(|u| *u == update_codebase("1.4")),
                format!(
                    "{:?}, job {:?}, record {rec:?}, asked {asked:?}",
                    app.win().overlay.mode,
                    app.webstore.busy_with()
                ),
            );
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Store(crate::webstore::StoreCmd::No)));
        }
        311 => {
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| (e.version.clone(), e.enabled));
            check(
                "update-runs-after-the-question-closes",
                overlay_closed(app)
                    && app.webstore.busy_with().is_none()
                    && rec == Some(("1.4".into(), true))
                    && home.join("1.4").join("manifest.json").is_file()
                    && !home.join("1.1").exists(),
                format!(
                    "{:?}, job {:?}, record {rec:?}, 1.1 {}",
                    app.win().overlay.mode,
                    app.webstore.busy_with(),
                    home.join("1.1").exists()
                ),
            );
            // The daily timer, with the last check long ago.
            app.extensions.set_last_update_check(0);
            remember("upd-asked", crate::webstore::fake::asked().len() as i64);
            app.handle(UserEvent::UpdateTimer);
        }
        312 => {
            let asked = crate::webstore::fake::asked();
            let new = &asked[(recall("upd-asked") as usize).min(asked.len())..];
            let now = crate::history::now_secs();
            let last = app.extensions.last_update_check();
            check(
                "update-timer-checks-when-due",
                new.len() == 1
                    && new[0].contains("response=updatecheck")
                    && last.is_some_and(|l| l + 60 >= now && l <= now + 60),
                format!("asked {new:?}, last {last:?}, now {now}"),
            );
            // A tick right after: not due.
            remember("upd-asked", asked.len() as i64);
            app.handle(UserEvent::UpdateTimer);
        }
        313 => {
            let asked = crate::webstore::fake::asked();
            let new = &asked[(recall("upd-asked") as usize).min(asked.len())..];
            check(
                "update-timer-waits-a-day",
                new.is_empty() && app.webstore.busy_with().is_none(),
                format!("asked {new:?}"),
            );
            // A version that wants more, found by the page's button with
            // the page open: the question comes over the page. In front to
            // step 318 (`App::in_front`).
            app.foreground = Some(true);
            crate::ext_ui::open(app);
            serve_update_check(&update_id(), "1.5", None);
            overlay_click(app, "#x-check");
        }
        314 => {
            let id = update_id();
            let shown = app.win().overlay.view().is_some_and(visible);
            check(
                "update-asks-over-the-extensions-page",
                app.win().overlay.mode == Mode::Store && shown && app.webstore.busy_with() == Some(id.as_str()),
                format!("{:?}, visible {shown}, job {:?}", app.win().overlay.mode, app.webstore.busy_with()),
            );
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Store(crate::webstore::StoreCmd::No)));
        }
        315 => {
            // "No": the old version stays, and the page is back.
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| (e.version.clone(), e.enabled));
            let shown = app.win().overlay.view().is_some_and(visible);
            check(
                "update-no-returns-to-the-extensions-page",
                app.win().overlay.mode == Mode::Extensions
                    && shown
                    && app.webstore.busy_with().is_none()
                    && rec == Some(("1.4".into(), true))
                    && !home.join("1.5").exists(),
                format!(
                    "{:?}, visible {shown}, job {:?}, record {rec:?}, 1.5 {}",
                    app.win().overlay.mode,
                    app.webstore.busy_with(),
                    home.join("1.5").exists()
                ),
            );
            // The same 1.5, found by the daily timer with the page open: it
            // asks over the page too. Every folder name it could unpack to
            // is taken, so after "Update" its install fails.
            for name in update_blockers() {
                let _ = std::fs::write(home.join(name), b"");
            }
            serve_update_check(&id, "1.5", None);
            app.extensions.set_last_update_check(0);
            app.handle(UserEvent::UpdateTimer);
        }
        316 => {
            let id = update_id();
            let shown = app.win().overlay.view().is_some_and(visible);
            check(
                "update-timer-asks-over-the-extensions-page",
                app.win().overlay.mode == Mode::Store && shown && app.webstore.busy_with() == Some(id.as_str()),
                format!("{:?}, visible {shown}, job {:?}", app.win().overlay.mode, app.webstore.busy_with()),
            );
        }
        317 => {
            // "Update", once the answer delay is over.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Store(crate::webstore::StoreCmd::Yes)));
        }
        318 => {
            // The install failed: not said in a question left over the page
            // (its "Close" would leave the page gone), but under the
            // extension's row on the page, which is back.
            let id = update_id();
            let home = app.extensions.root().map_or_else(|| PathBuf::from("."), |r| r.join(&id));
            let rec = app.extensions.records().iter().find(|e| e.id == id).map(|e| (e.version.clone(), e.enabled));
            let shown = app.win().overlay.view().is_some_and(visible);
            let unseen = app.extensions.last_error().cloned();
            let state = format!(
                "{:?}, visible {shown}, job {:?}, record {rec:?}, unseen {unseen:?}",
                app.win().overlay.mode,
                app.webstore.busy_with()
            );
            let back = app.win().overlay.mode == Mode::Extensions
                && shown
                && app.webstore.busy_with().is_none()
                && rec == Some(("1.4".into(), true))
                && unseen.is_none();
            const ROW_JS: &str = "(() => { const row = document.querySelector('#x-list li[data-id=\"__ID__\"] > p.text-danger');                 return `row=${row ? row.textContent : ''};top=${document.getElementById('x-error').hidden}`; })()";
            overlay_eval(
                app,
                "update-install-error-shows-on-the-extensions-page",
                &ROW_JS.replace("__ID__", &id),
                move |r| {
                    check(
                        "update-install-error-shows-on-the-extensions-page",
                        back && field(&r, "row").starts_with("Last error: The extension could not be added (")
                            && field(&r, "top") == "true",
                        format!("{r}; {state}"),
                    );
                },
            );
            for name in update_blockers() {
                let _ = std::fs::remove_file(home.join(name));
            }
            crate::overlay::close(app);
            app.focus_after_switch();
            app.foreground = None;
        }
        319 => {
            // The new tab page.
            crate::overlay::close(app);
            remember("nt-tabs", app.win().tabs.len() as i64);
            press(app, vk::T, CTRL);
            // Shown before its page is written in: on the page's colour, not white.
            let made = app.active_view().and_then(crate::native::default_background);
            let page = crate::app::blank_background(app.win().window.theme());
            check(
                "new-tab-starts-on-the-new-tab-page-colour",
                made == Some(page),
                format!("{made:?}, the page's {page:?}"),
            );
            // A new tab that leaves its blank page before that page is in
            // (its load has not even completed: this is the same step) gets
            // white back at once, so a site with no background of its own is
            // never drawn on the dark colour. Three more new tabs, closed again,
            // so the one above is still the only new one for step 320.
            let ctrl_t = app.win().tabs.active();
            let white = Some((255, 255, 255, 255));
            let background = |app: &App, id: Option<TabId>| {
                id.and_then(|id| app.view(id)).and_then(crate::native::default_background)
            };
            // An address that commits (as a link or a script would make it).
            let other = app.open_tab(crate::url::BLANK, crate::tabs::Placement::End, false).ok();
            let before = background(app, other);
            if let Some(id) = other {
                app.handle(UserEvent::Page(id, crate::app::PageEvent::Url("https://example.com/".into())));
            }
            let after = background(app, other);
            check(
                "new-tab-left-for-an-address-gets-white-back-at-once",
                before == Some(page) && after == white,
                format!("{before:?} -> {after:?}"),
            );
            // An address typed into the address bar.
            let typed = app.open_tab(crate::url::BLANK, crate::tabs::Placement::End, true).ok();
            let before = background(app, typed);
            app.navigate("https://example.com/");
            let after = background(app, typed);
            check(
                "new-tab-given-a-typed-address-gets-white-back-at-once",
                before == Some(page) && after == white && app.win().tabs.active() == typed,
                format!("{before:?} -> {after:?}"),
            );
            // A load that completes in a tab that is no longer a new tab
            // page: `newtab::fill` sends no script, so no answer will untint
            // it, and white comes back at the load's end.
            let unfilled = app.open_tab(crate::url::BLANK, crate::tabs::Placement::End, false).ok();
            let before = background(app, unfilled);
            if let Some(id) = unfilled {
                if let Some(t) = app.win_mut().tabs.get_mut(id) {
                    t.new_tab_page = false;
                }
                app.handle(UserEvent::Page(id, crate::app::PageEvent::Loading(false)));
            }
            let after = background(app, unfilled);
            check(
                "new-tab-that-gets-no-page-gets-white-back-at-once",
                before == Some(page) && after == white,
                format!("{before:?} -> {after:?}"),
            );
            for id in [other, typed, unfilled].into_iter().flatten() {
                app.close_tab(id, false);
            }
            if let Some(id) = ctrl_t {
                app.activate(id);
            }
        }
        320 => {
            check(
                "ctrl-t-tab-stays-blank",
                app.win().tabs.len() as i64 == recall("nt-tabs") + 1 && active_url(app) == crate::url::BLANK,
                format!("{} tabs, {}", app.win().tabs.len(), active_url(app)),
            );
            // The page is in and draws its own background: the next page the
            // tab loads is drawn on WebView2's white again.
            let now = app.active_view().and_then(crate::native::default_background);
            check(
                "new-tab-gives-white-back-once-its-page-is-in",
                now == Some((255, 255, 255, 255)),
                format!("{now:?}"),
            );
            page_eval(app, "newtab-fills-a-new-blank-tab", NEWTAB_JS, |r| {
                check(
                    "newtab-fills-a-new-blank-tab",
                    field(&r, "main") == "true"
                        && field(&r, "ph") == crate::i18n::t("newtab.search")
                        && field(&r, "bad") == "0",
                    &r,
                );
            });
            page_js(
                app,
                "document.getElementById('xb-q').value = 'example.com'; document.getElementById('xb-search').requestSubmit();",
            );
        }
        321 => {
            check(
                "newtab-search-box-goes-to-an-address",
                active_url(app).starts_with("https://example.com"),
                active_url(app),
            );
            // A home address, through the settings page (at its Startup
            // section, where the box is).
            remember("home-from", app.win().tabs.active().map_or(0, i64::from));
            open_settings_then(
                app,
                Some(crate::settings::Section::Startup),
                "document.getElementById('s-home').value = ' example.org '; document.getElementById('s-home-apply').click();",
            );
        }
        322 => {
            check(
                "home-setting-takes-a-web-address",
                app.settings.home_url() == "https://example.org",
                app.settings.home_url(),
            );
            settings_eval(app, "home-setting-says-so", HOME_STATUS_JS, |r| {
                check(
                    "home-setting-says-so",
                    field(&r, "s") == "Home page changed." && field(&r, "v") == "https://example.org",
                    &r,
                );
            });
            settings_js(
                app,
                "const h = document.getElementById('s-home'); h.focus(); h.value = 'javascript:alert(1)'; \
                 h.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));",
            );
        }
        323 => {
            check(
                "home-setting-refuses-a-script",
                app.settings.home_url() == "https://example.org",
                app.settings.home_url(),
            );
            settings_eval(app, "home-setting-says-it-refused", HOME_STATUS_JS, |r| {
                // The refused text stays in the box, to be corrected.
                check(
                    "home-setting-says-it-refused",
                    field(&r, "s") == "Enter a web address, for example example.com."
                        && field(&r, "v") == "javascript:alert(1)",
                    &r,
                );
            });
            // The home button acts on the page the settings tab was opened
            // from (the settings tab stays: the script above runs in it).
            app.activate(recall("home-from") as TabId);
            ui_js(app, "document.getElementById('home').click()");
        }
        324 => {
            check(
                "home-button-goes-to-the-home-address",
                active_url(app).starts_with("https://example.org"),
                active_url(app),
            );
            open_settings_then(
                app,
                Some(crate::settings::Section::Startup),
                "document.getElementById('s-home-reset').click();",
            );
        }
        325 => {
            check(
                "home-setting-resets-to-the-new-tab-page",
                app.settings.home_url() == crate::url::BLANK,
                app.settings.home_url(),
            );
            close_settings(app);
            ui_js(app, "document.getElementById('home').click()");
        }
        326 => {
            check("home-button-opens-the-new-tab-page", active_url(app) == crate::url::BLANK, active_url(app));
            page_eval(app, "newtab-lists-visited-sites", NEWTAB_JS, |r| {
                check(
                    "newtab-lists-visited-sites",
                    field(&r, "main") == "true" && field(&r, "ex") == "true" && field(&r, "bad") == "0",
                    &r,
                );
            });
        }
        // ---- Privacy (src/privacy.rs): tracking parameters, HTTPS-only,
        // Global Privacy Control ----
        327 => {
            crate::overlay::close(app);
            let port = serve_privacy_page();
            check("privacy-server-started", port.is_ok(), format!("{port:?}"));
            let port = port.unwrap_or(0);
            remember("privacy-port", i64::from(port));
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate(format!("http://127.0.0.1:{port}/gpc?utm_source=x&a=1&fbclid=y#f")),
            ));
        }
        328 => {
            let port = recall("privacy-port");
            let want = format!("http://127.0.0.1:{port}/gpc?a=1#f");
            check(
                "strip-tracking-before-the-load",
                active_url(app) == want,
                format!("{} (want {want})", active_url(app)),
            );
            check(
                "https-only-leaves-loopback-alone",
                active_url(app).starts_with("http://127.0.0.1:"),
                active_url(app),
            );
            let hits = privacy_hits();
            let ours: Vec<_> = hits.iter().filter(|(p, _)| p.starts_with("/gpc")).collect();
            check(
                "strip-tracking-server-never-sees-them",
                ours.iter().any(|(p, _)| p == "/gpc?a=1")
                    && !ours.iter().any(|(p, _)| p.contains("utm_") || p.contains("fbclid")),
                format!("{hits:?}"),
            );
            check(
                "gpc-header-on-page-and-subresource",
                ours.iter().any(|(p, _)| p == "/gpc-img") && ours.iter().all(|(_, gpc)| *gpc),
                format!("{hits:?}"),
            );
            page_eval(app, "gpc-seen-by-pages", "`gpc=${navigator.globalPrivacyControl}`", |r| {
                check("gpc-seen-by-pages", field(&r, "gpc") == "true", &r);
            });
            PRIVACY_HITS.lock().unwrap().clear();
            page_js(app, "location.href = '/gpc?utm_source=z&b=2&gclid=w';");
        }
        329 => {
            // A navigation the page starts itself: its hook rewrites it.
            let port = recall("privacy-port");
            let want = format!("http://127.0.0.1:{port}/gpc?b=2");
            check(
                "strip-tracking-from-page-links",
                active_url(app) == want,
                format!("{} (want {want})", active_url(app)),
            );
            let hits = privacy_hits();
            let leaked = hits.iter().any(|(p, _)| p.contains("utm_") || p.contains("gclid"));
            log(&format!("INFO page link, server saw the tracked request first: {leaked} {hits:?}"));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(HTTPS_ONLY_HTTP.into())));
        }
        330 => {
            // msftconnecttest.com's https answers with a certificate the
            // browser does not trust (the test hosts' untrusted server, as
            // the real one answers with another name's): the upgrade fails.
            check(
                "https-only-tries-https-first",
                active_url(app) == HTTPS_ONLY_HTTP.replacen("http:", "https:", 1),
                active_url(app),
            );
            page_eval(app, "https-only-failure-offers-http", HTTPS_ONLY_JS, |r| {
                log(&format!("INFO https-only page: {r}"));
                check(
                    "https-only-failure-offers-http",
                    field(&r, "doc").starts_with("chrome-error:")
                        && field(&r, "h1") == crate::error_page::https_only_texts().0
                        && field(&r, "url") == HTTPS_ONLY_HTTP
                        && field(&r, "open") == crate::i18n::t("error.open-http")
                        && field(&r, "retry") == "Try again",
                    &r,
                );
                // Any failure shows the page; only a certificate error says
                // the upgrade failed for the reason the test hosts set up (the
                // hook records it before it fills the page, so it is here).
                let https = HTTPS_ONLY_HTTP.replacen("http:", "https:", 1);
                let seen = navigation_error(&https);
                check(
                    "https-only-failure-is-a-certificate-error",
                    seen.is_some_and(|s| crate::error_page::kind(s) == Some(crate::error_page::Kind::Certificate)),
                    match seen {
                        Some(s) => format!("{https} failed with {} ({s}), not a certificate error", status_name(s)),
                        None => format!("no failed navigation to {https} was seen"),
                    },
                );
            });
            page_js(app, "document.getElementById('xb-error-open').click()");
        }
        331 => {
            check("https-only-opens-http-when-asked", active_url(app) == HTTPS_ONLY_HTTP, active_url(app));
            page_eval(app, "https-only-http-page-is-the-sites", "`doc=${document.URL}`", |r| {
                check("https-only-http-page-is-the-sites", field(&r, "doc") == HTTPS_ONLY_HTTP, &r);
            });
            // Until a rewritten load commits, the bar names the page shown, not
            // the address it asked for. (Here and not in step 329: the load is
            // real, and there it would take the next address's https offer away.
            // This host has its exception already.)
            if let Some(id) = app.win().tabs.active() {
                let url = HTTPS_ONLY_HTTP.replacen("?https-only", "?rewritten", 1);
                app.handle(UserEvent::Page(id, crate::app::PageEvent::Rewrite { url, nav: 0 }));
            }
            check("rewrite-keeps-the-address-until-it-commits", active_url(app) == HTTPS_ONLY_HTTP, active_url(app));
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate("http://www.msftconnecttest.com/connecttest.txt?again".into()),
            ));
        }
        332 => {
            check(
                "https-only-exception-lasts-the-session",
                active_url(app) == "http://www.msftconnecttest.com/connecttest.txt?again",
                active_url(app),
            );
            // The "open http" address answers only the HTTPS-only page.
            page_js(app, &format!("location.href = '{}'", crate::privacy::HTTP_SENTINEL));
        }
        333 => {
            let id = app.win().tabs.active().unwrap();
            let loading = app.win().tabs.get(id).is_some_and(|t| t.loading);
            check(
                "https-only-sentinel-refused-elsewhere",
                active_url(app) == "http://www.msftconnecttest.com/connecttest.txt?again"
                    && page_url(app) == active_url(app)
                    && !loading,
                format!("url {}, page {}, loading {loading}", active_url(app), page_url(app)),
            );
            crate::settings::open(app, Some(crate::settings::Section::Privacy));
        }
        334 => {
            check(
                "privacy-settings-open",
                settings_shows(app),
                format!("active {:?}, settings tab {:?}", app.win().tabs.active(), app.win().tabs.settings_tab()),
            );
            settings_js(app, "for (const id of ['s-https', 's-strip', 's-gpc']) document.getElementById(id).click();");
        }
        335 => {
            let s = &app.settings.value;
            check("privacy-switches-turn-off", !s.https_only && !s.strip_params && !s.gpc, format!("{s:?}"));
            let flushed = crate::store::flush(Duration::from_secs(2));
            let file = crate::store::data_dir()
                .map(|d| d.join("settings.json"))
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            check(
                "privacy-settings-written-to-settings-json",
                flushed
                    && file.contains("\"https_only\":false")
                    && file.contains("\"strip_params\":false")
                    && file.contains("\"gpc\":false"),
                &file,
            );
            close_settings(app);
            PRIVACY_HITS.lock().unwrap().clear();
            let port = recall("privacy-port");
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Navigate(format!("http://127.0.0.1:{port}/gpc?utm_source=x&a=1")),
            ));
        }
        336 => {
            let port = recall("privacy-port");
            let want = format!("http://127.0.0.1:{port}/gpc?utm_source=x&a=1");
            check("strip-off-keeps-the-address", active_url(app) == want, format!("{} (want {want})", active_url(app)));
            let hits = privacy_hits();
            check(
                "gpc-off-sends-no-header",
                hits.iter().any(|(p, _)| p.starts_with("/gpc?utm_source=x")) && hits.iter().all(|(_, gpc)| !*gpc),
                format!("{hits:?}"),
            );
            page_eval(app, "gpc-off-hidden-from-new-pages", "`gpc=${navigator.globalPrivacyControl}`", |r| {
                check("gpc-off-hidden-from-new-pages", field(&r, "gpc") != "true", &r);
            });
        }
        337 => {
            // The site information panel, on the loopback page of the privacy
            // steps: something stored first, for the deletion to remove.
            page_js(app, "localStorage.setItem('xbsite', '1'); document.cookie = 'xbsite=1; max-age=3600; path=/';");
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Site(SiteCmd::Open(120))));
        }
        338 => {
            let want = format!("http://127.0.0.1:{}", recall("privacy-port"));
            check(
                "site-info-opens-for-the-page",
                app.win().overlay.mode == Mode::SiteInfo && app.win().site.origin() == want,
                format!("{:?} {} (want {want})", app.win().overlay.mode, app.win().site.origin()),
            );
            overlay_eval(app, "site-info-panel-drawn", SITE_JS, |r| {
                check(
                    "site-info-panel-drawn",
                    field(&r, "hidden") == "false"
                        && field(&r, "host") == "127.0.0.1"
                        && field(&r, "names") == "Location,Camera,Microphone,Notifications,Clipboard,Autoplay"
                        && field(&r, "geo") == "0"
                        && field(&r, "focus") == "INPUT",
                    &r,
                );
            });
            ui_eval(app, "site-info-button-expanded", SITE_BUTTON_JS, |r| {
                check("site-info-button-expanded", r == "tag=BUTTON;in=true;popup=dialog;expanded=true", &r);
            });
            page_eval(
                app,
                "site-data-stored",
                "`ls=${localStorage.getItem('xbsite')};ck=${document.cookie.includes('xbsite=1')}`",
                |r| {
                    check("site-data-stored", field(&r, "ls") == "1" && field(&r, "ck") == "true", &r);
                },
            );
            overlay_js(app, "document.querySelector('#si-perms input[name=\"si-k-3\"][value=\"2\"]').click()");
        }
        339 => {
            let origin = app.win().site.origin().to_string();
            if let Some(v) = app.content_view() {
                let o = origin.clone();
                crate::native::site_permissions(v, move |list| {
                    let set = list.as_deref().map(|l| crate::site_info::perms_of(l, &o));
                    check(
                        "site-permission-kept-in-profile",
                        set == Some(vec![(3, crate::site_info::BLOCK)]),
                        format!("{set:?} {list:?}"),
                    );
                });
            }
            overlay_eval(app, "site-permission-panel-says-saved", SITE_JS, |r| {
                check(
                    "site-permission-panel-says-saved",
                    field(&r, "geo") == "2" && field(&r, "status") == crate::i18n::t(crate::site_info::SAID_SAVED),
                    &r,
                );
            });
            overlay_js(app, "document.querySelector('#si-perms input[name=\"si-k-3\"][value=\"0\"]').click()");
        }
        340 => {
            let origin = app.win().site.origin().to_string();
            if let Some(v) = app.content_view() {
                crate::native::site_permissions(v, move |list| {
                    let set = list.as_deref().map(|l| crate::site_info::perms_of(l, &origin));
                    check("site-permission-back-to-ask", set == Some(Vec::new()), format!("{set:?}"));
                });
            }
            // The button asks first; "Delete" answers.
            overlay_eval(
                app,
                "site-data-clear-asks-first",
                "(() => { const g = (id) => document.getElementById(id); g('si-clear').click(); \
                  const asked = !g('si-confirm').hidden && g('si-actions').hidden && document.activeElement === g('si-no'); \
                  g('si-yes').click(); return `asked=${asked}`; })()",
                |r| check("site-data-clear-asks-first", r == "asked=true", &r),
            );
        }
        341 => {
            check("site-data-deleted", app.win().site.cleared == Some(true), format!("{:?}", app.win().site.cleared));
            overlay_eval(app, "site-data-panel-says-deleted", SITE_JS, |r| {
                check(
                    "site-data-panel-says-deleted",
                    field(&r, "status") == crate::i18n::t(crate::site_info::SAID_CLEARED),
                    &r,
                );
            });
            // The mark again: the panel closes, the button says so.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Site(SiteCmd::Open(120))));
            check(
                "site-info-mark-toggles-it-closed",
                app.win().overlay.mode == Mode::Hidden,
                format!("{:?}", app.win().overlay.mode),
            );
            ui_eval(app, "site-info-button-collapsed", SITE_BUTTON_JS, |r| {
                check("site-info-button-collapsed", field(&r, "expanded") == "false", &r);
            });
            let url = active_url(app);
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(url)));
        }
        342 => {
            page_eval(
                app,
                "site-data-gone-after-reload",
                "`ls=${localStorage.getItem('xbsite')};ck=${document.cookie.includes('xbsite=1')}`",
                |r| {
                    check("site-data-gone-after-reload", field(&r, "ls") == "null" && field(&r, "ck") == "false", &r);
                },
            );
        }
        343 => {
            // Pinned tabs. Two tabs are left: `a` and the active `b` (the loopback
            // page of the site steps, so it is saved in the session).
            crate::overlay::close(app);
            let ids: Vec<TabId> = app.win().tabs.ids().collect();
            let (Some(&a), Some(&b)) = (ids.first(), ids.get(1)) else {
                return check("pin-moves-the-tab-first", false, app.win().tabs.to_json());
            };
            remember("pin-a", a as i64);
            remember("pin-b", b as i64);
            send_ui(app, &format!("activate:{b}"));
            send_ui(app, &format!("pin:{b}"));
            check(
                "pin-moves-the-tab-first",
                tab_order(app) == [b, a]
                    && is_pinned(app, b)
                    && !is_pinned(app, a)
                    && app.win().tabs.active() == Some(b),
                app.win().tabs.to_json(),
            );
            press(app, vk::W, CTRL);
            check(
                "ctrl-w-leaves-a-pinned-tab-open",
                app.win().tabs.get(b).is_some() && app.win().tabs.len() == 2,
                app.win().tabs.to_json(),
            );
            send_ui(app, &format!("close:{b}"));
            check(
                "close-command-leaves-a-pinned-tab-open",
                app.win().tabs.get(b).is_some() && app.win().tabs.len() == 2,
                app.win().tabs.to_json(),
            );
            send_ui(app, &format!("move:{a}:0"));
            send_ui(app, &format!("move:{b}:1"));
            check("moves-never-mix-pinned-and-unpinned", tab_order(app) == [b, a], app.win().tabs.to_json());
            send_ui(app, &format!("activate:{a}"));
            press(app, vk::PRIOR, CTRL_SHIFT);
            check(
                "ctrl-shift-pgup-stops-at-the-pinned-tabs",
                tab_order(app) == [b, a] && app.win().tabs.active() == Some(a),
                app.win().tabs.to_json(),
            );
            // The strip's own closes: middle-click and Delete send nothing for it.
            ui_js(
                app,
                &format!(
                    "(() => {{ const t = document.querySelector('[data-id=\"{b}\"]'); \
                     t.dispatchEvent(new MouseEvent('auxclick', {{ button: 1, bubbles: true }})); t.focus(); \
                     t.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Delete', bubbles: true, cancelable: true }})); }})()"
                ),
            );
            let saved = saved_tabs(app);
            let url = app.win().tabs.get(b).map(|t| t.url.clone()).unwrap_or_default();
            check(
                "session-saves-the-pinned-flag",
                saved.first().is_some_and(|t| t["pinned"] == true && t["url"] == url.as_str())
                    && saved.iter().filter(|t| t.get("pinned").is_some()).count() == 1,
                format!("{saved:?}"),
            );
        }
        344 => {
            let (a, b) = (recall("pin-a") as TabId, recall("pin-b") as TabId);
            check(
                "middle-click-and-delete-leave-a-pinned-tab-open",
                app.win().tabs.get(b).is_some() && app.win().tabs.len() == 2,
                app.win().tabs.to_json(),
            );
            ui_eval(
                app,
                "pinned-tab-is-first-and-marked",
                &format!(
                    "(() => {{ const t = document.querySelector('[data-id=\"{b}\"]'), u = document.querySelector('[data-id=\"{a}\"]'); \
                     const shown = (el) => getComputedStyle(el).display !== 'none'; const name = t.getAttribute('aria-label'); \
                     return `pinned=${{t.hasAttribute('data-pinned')}};other=${{u.hasAttribute('data-pinned')}};\
                     first=${{document.querySelector('#tablist [role=tab]') === t}};says=${{name.endsWith(' (pinned)')}};\
                     other_says=${{u.getAttribute('aria-label').includes('(pinned)')}};tip=${{t.title === name}};\
                     w=${{t.getBoundingClientRect().width}};close=${{shown(t.querySelector('.close'))}};\
                     title=${{shown(t.querySelector('.title'))}};fav=${{shown(t.querySelector('.fav'))}}`; }})()"
                ),
                |r| {
                    check(
                        "pinned-tab-is-first-and-marked",
                        field(&r, "pinned") == "true" && field(&r, "other") == "false" && field(&r, "first") == "true",
                        &r,
                    );
                    check(
                        "pinned-tab-name-says-pinned",
                        field(&r, "says") == "true" && field(&r, "other_says") == "false" && field(&r, "tip") == "true",
                        &r,
                    );
                    check(
                        "pinned-tab-is-narrow-icon-only",
                        num(&r, "w") < 60.0
                            && field(&r, "close") == "false"
                            && field(&r, "title") == "false"
                            && field(&r, "fav") == "true",
                        &r,
                    );
                },
            );
            tab_context_menu(app, a);
        }
        345 => {
            let a = recall("pin-a") as TabId;
            check(
                "tab-context-menu-opens",
                app.win().overlay.mode == Mode::TabMenu && app.win().overlay.menu_tab == Some(a),
                format!("{:?} {:?}", app.win().overlay.mode, app.win().overlay.menu_tab),
            );
            overlay_eval(app, "tab-context-menu-offers-pin-and-close", TAB_MENU_JS, |r| {
                check(
                    "tab-context-menu-offers-pin-and-close",
                    field(&r, "shown") == "true"
                        && field(&r, "pin") == "Pin tab"
                        && field(&r, "close") == "true"
                        && field(&r, "focus") == "true",
                    &r,
                );
            });
            overlay_click(app, "#t-pin");
        }
        346 => {
            let (a, b) = (recall("pin-a") as TabId, recall("pin-b") as TabId);
            check(
                "tab-context-menu-pin-pins-and-closes",
                tab_order(app) == [b, a] && is_pinned(app, a) && is_pinned(app, b) && overlay_closed(app),
                format!("{:?}: {}", app.win().overlay.mode, app.win().tabs.to_json()),
            );
            let want = a.to_string();
            ui_eval(
                app,
                "tab-context-menu-gives-focus-back-to-the-tab",
                "String(document.activeElement.dataset.id)",
                move |r| {
                    check("tab-context-menu-gives-focus-back-to-the-tab", r == want, format!("{r}, want {want}"));
                },
            );
            // The keyboard way, on the pinned tab: Shift+F10 on the focused tab.
            ui_js(
                app,
                &format!(
                    "(() => {{ const t = document.querySelector('[data-id=\"{b}\"]'); t.focus();                      t.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'F10', shiftKey: true, bubbles: true, cancelable: true }})); }})()"
                ),
            );
        }
        347 => {
            let b = recall("pin-b") as TabId;
            check(
                "shift-f10-opens-the-menu-of-a-pinned-tab",
                app.win().overlay.mode == Mode::TabMenu && app.win().overlay.menu_tab == Some(b),
                format!("{:?} {:?}", app.win().overlay.mode, app.win().overlay.menu_tab),
            );
            overlay_eval(app, "tab-context-menu-of-a-pinned-tab-offers-unpin-only", TAB_MENU_JS, |r| {
                check(
                    "tab-context-menu-of-a-pinned-tab-offers-unpin-only",
                    field(&r, "pin") == "Unpin tab" && field(&r, "close") == "false" && field(&r, "focus") == "true",
                    &r,
                );
            });
            overlay_js(app, &key_js("Escape"));
        }
        348 => {
            let (a, b) = (recall("pin-a") as TabId, recall("pin-b") as TabId);
            check(
                "tab-context-menu-esc-closes-it",
                overlay_closed(app) && app.win().overlay.menu_tab.is_none() && is_pinned(app, a) && is_pinned(app, b),
                format!("{:?}: {}", app.win().overlay.mode, app.win().tabs.to_json()),
            );
            let want = b.to_string();
            ui_eval(
                app,
                "tab-context-menu-esc-gives-focus-back",
                "String(document.activeElement.dataset.id)",
                move |r| {
                    check("tab-context-menu-esc-gives-focus-back", r == want, format!("{r}, want {want}"));
                },
            );
            // The main menu's item works on the active tab (`a`, pinned now).
            app.handle(UserEvent::Shortcut(here(app), Shortcut::Menu));
            overlay_eval(app, "menu-pin-item-says-unpin", "document.getElementById('m-pin').textContent", |r| {
                check("menu-pin-item-says-unpin", r == "Unpin tab", &r);
            });
            overlay_click(app, "[data-item=pin-tab]");
        }
        349 => {
            let (a, b) = (recall("pin-a") as TabId, recall("pin-b") as TabId);
            check(
                "menu-pin-item-unpins-the-active-tab",
                tab_order(app) == [b, a] && !is_pinned(app, a) && is_pinned(app, b) && overlay_closed(app),
                format!("{:?}: {}", app.win().overlay.mode, app.win().tabs.to_json()),
            );
            // Leave a plain strip for the last step, which closes the tabs.
            send_ui(app, &format!("pin:{b}"));
            check(
                "unpinning-restores-a-plain-strip",
                app.win().tabs.pinned_count() == 0 && app.win().tabs.len() == 2,
                app.win().tabs.to_json(),
            );
            let saved = saved_tabs(app);
            check(
                "session-drops-the-pinned-flag-when-unpinned",
                !saved.is_empty() && saved.iter().all(|t| t.get("pinned").is_none()),
                format!("{saved:?}"),
            );
            // The bookmark and clear-at-quit steps below run on `b`, the
            // loopback page.
            send_ui(app, &format!("activate:{b}"));
        }
        350 => bm_import_start(app),
        351 => bm_import_check(app),
        352 => bm_export_check(app),
        353 => bm_transfer_guards(app),
        // ---- Clearing browsing data at quit (src/exit_clear.rs) ----
        354 => {
            check("history-has-pages-to-clear", app.history.pages() > 0, app.history.pages());
            page_js(app, EXIT_DATA_SET_JS);
            remember("exit-page", app.win().tabs.active().map_or(0, i64::from));
            crate::settings::open(app, Some(crate::settings::Section::Privacy));
        }
        355 => {
            check(
                "exit-clear-is-off-by-default",
                !app.settings.value.exit_clear && exit_marker(app) == "0,0,0",
                exit_marker(app),
            );
            settings_eval(app, "exit-clear-switch-drawn-off", EXIT_CLEAR_JS, |r| {
                check("exit-clear-switch-drawn-off", field(&r, "on") == "false" && field(&r, "kinds") == "false", &r);
            });
            settings_js(app, "document.getElementById('s-exit').click()");
        }
        356 => {
            let s = &app.settings.value;
            check(
                "exit-clear-switch-turns-on-with-every-kind",
                s.exit_clear && s.exit_clear_history && s.exit_clear_cookies && s.exit_clear_cache,
                format!("{s:?}"),
            );
            check("exit-clear-marker-armed", exit_marker(app) == "1,1,1", exit_marker(app));
            settings_eval(app, "exit-clear-kinds-drawn", EXIT_CLEAR_JS, |r| {
                check("exit-clear-kinds-drawn", r == "on=true;kinds=true;h=true;k=true;c=true", &r);
            });
            settings_js(app, "document.getElementById('s-exit-cache').click()");
        }
        357 => {
            check(
                "exit-clear-cache-left-out",
                !app.settings.value.exit_clear_cache,
                format!("{:?}", app.settings.value),
            );
            check("exit-clear-marker-follows-the-kinds", exit_marker(app) == "1,1,0", exit_marker(app));
            // In the page it was stored in, behind the settings tab.
            let page = app.view(recall("exit-page") as TabId);
            eval(page, "exit-clear-data-stored", EXIT_DATA_JS, |r| {
                check("exit-clear-data-stored", field(&r, "ls") == "1" && field(&r, "ck") == "true", &r);
            });
            settings_js(app, "document.getElementById('s-exit-cache').click()");
        }
        358 => {
            check("exit-clear-cache-back-in", app.settings.value.exit_clear_cache, format!("{:?}", app.settings.value));
            close_settings(app);
            // What a quit does once the window is hidden (`exit_clear::at_exit`).
            let want = crate::exit_clear::wanted(&app.settings.value);
            let failed = crate::exit_clear::clear_for_quit(app, want);
            check("exit-clear-finishes-in-time", !failed.any(), format!("{failed:?}"));
            check(
                "exit-clear-empties-history",
                app.history.pages() == 0 && app.closed.len() == 0,
                format!("{} pages, {} closed", app.history.pages(), app.closed.len()),
            );
            check("exit-clear-marker-disarmed", exit_marker(app) == "0,0,0", exit_marker(app));
            check(
                "exit-clear-forgets-the-tabs",
                crate::exit_clear::forgets_tabs(&app.settings.value),
                "history not chosen",
            );
            let url = active_url(app);
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(url)));
        }
        359 => {
            page_eval(app, "exit-clear-site-data-gone", EXIT_DATA_JS, |r| {
                check("exit-clear-site-data-gone", field(&r, "ls") == "null" && field(&r, "ck") == "false", &r);
            });
            page_js(app, EXIT_DATA_SET_JS);
            // The next save arms the marker again, as a run with the switch on does.
            crate::exit_clear::on_settings_changed(app);
        }
        360 => {
            page_eval(app, "exit-clear-data-stored-again", EXIT_DATA_JS, |r| {
                check("exit-clear-data-stored-again", field(&r, "ls") == "1" && field(&r, "ck") == "true", &r);
            });
            check("exit-clear-marker-armed-again", exit_marker(app) == "1,1,1", exit_marker(app));
        }
        361 => {
            // A start after a crash: the marker read from disk decides what is
            // owed, even with the switch turned off since.
            let Some(dir) = app.settings.exit_marker.path().and_then(|p| p.parent()).map(PathBuf::from) else {
                check("exit-clear-marker-has-a-folder", false, "no marker path");
                return;
            };
            app.settings.exit_marker = crate::exit_clear::Marker::open(Some(dir.as_path()));
            app.settings.value.exit_clear = false;
            let forget = crate::exit_clear::at_start(app);
            check("exit-clear-start-forgets-the-tabs", forget, "the last session would come back");
            check("exit-clear-start-empties-history", app.history.pages() == 0, app.history.pages());
            check("exit-clear-start-rearms-as-the-switch-says", exit_marker(app) == "0,0,0", exit_marker(app));
            app.settings.value.exit_clear = true;
            crate::exit_clear::on_settings_changed(app);
            let url = active_url(app);
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(url)));
        }
        362 => {
            page_eval(app, "exit-clear-start-clears-site-data", EXIT_DATA_JS, |r| {
                check("exit-clear-start-clears-site-data", field(&r, "ls") == "null" && field(&r, "ck") == "false", &r);
            });
            // The switch stays on: the quit below clears through a hidden
            // webview, as there is no tab left by then.
            crate::settings::open(app, Some(crate::settings::Section::Appearance));
        }
        363 => {
            let a = app.settings.value.appearance;
            check(
                "appearance-defaults-to-windows",
                a == crate::settings::Appearance::System && schemes(app) == (Some(0), Some(0)),
                format!("{a:?} {:?}", schemes(app)),
            );
            settings_eval(app, "appearance-drawn-as-windows", APPEARANCE_JS, |r| {
                check("appearance-drawn-as-windows", r == "system", &r);
            });
            settings_click(app, "input[name=s-appearance][value=dark]");
        }
        364 => {
            let file = crate::store::data_dir()
                .map(|d| d.join("settings.json"))
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default();
            check(
                "appearance-dark-is-saved",
                app.settings.value.appearance == crate::settings::Appearance::Dark
                    && file.contains(r#""appearance":"dark""#),
                format!("{:?} in the app; file: {file}", app.settings.value.appearance),
            );
            check(
                "appearance-dark-sets-both-profiles",
                schemes(app) == (Some(2), Some(2)),
                format!("{:?}", schemes(app)),
            );
            check(
                "appearance-dark-sets-the-window",
                app.win().window.theme() == tao::window::Theme::Dark,
                format!("{:?}", app.win().window.theme()),
            );
            ui_eval(app, "appearance-dark-reaches-the-strip", PREFERS_DARK_JS, |r| {
                check("appearance-dark-reaches-the-strip", r == "true", &r);
            });
            web_eval(app, "appearance-dark-reaches-the-page", PREFERS_DARK_JS, |r| {
                check("appearance-dark-reaches-the-page", r == "true", &r);
            });
            settings_eval(app, "appearance-drawn-dark", APPEARANCE_JS, |r| {
                check("appearance-drawn-dark", r == "dark", &r);
            });
            settings_click(app, "input[name=s-appearance][value=light]");
        }
        365 => {
            check(
                "appearance-light-sets-both-profiles",
                schemes(app) == (Some(1), Some(1)),
                format!("{:?}", schemes(app)),
            );
            check(
                "appearance-light-sets-the-window",
                app.win().window.theme() == tao::window::Theme::Light,
                format!("{:?}", app.win().window.theme()),
            );
            web_eval(app, "appearance-light-reaches-the-page", PREFERS_DARK_JS, |r| {
                check("appearance-light-reaches-the-page", r == "false", &r);
            });
            settings_click(app, "input[name=s-appearance][value=system]");
        }
        366 => {
            let a = app.settings.value.appearance;
            check(
                "appearance-follows-windows-again",
                a == crate::settings::Appearance::System && schemes(app) == (Some(0), Some(0)),
                format!("{a:?} {:?}", schemes(app)),
            );
            close_settings(app);
        }
        367 => {
            // Taser's own update, as a check that found 99.0.0 leaves it
            // (the self-test build never asks GitHub, nor downloads).
            // Taser counts as in front to step 377 whoever uses the desktop
            // (`App::in_front`): the menu and the update page close on a
            // focus loss, and only these steps should close them.
            app.foreground = Some(true);
            crate::update::page::pretend_newer(app, "99.0.0", "Selftest release notes.");
            ui_eval(app, "update-dot-on-the-menu-button", MENU_BUTTON_LABEL_JS, |r| {
                check("update-dot-on-the-menu-button", r == "Menu, update available", &r);
            });
            // Opened by its button, as people do: the menu then has the
            // keyboard. (Opened from Rust after step 366 hid the Settings
            // page, it lost it to the page and closed before step 368.)
            let _ = app.win().ui.focus();
            ui_js(app, "document.getElementById('menu-btn').click()");
        }
        368 => {
            log(&format!(
                "INFO step 368: mode {:?} before the pick; Taser is the foreground window: {}",
                app.win().overlay.mode,
                crate::native::is_foreground(&app.win().window)
            ));
            overlay_eval(app, "menu-offers-the-update", MENU_UPDATE_ITEM_JS, |r| {
                check(
                    "menu-offers-the-update",
                    field(&r, "hidden") == "false" && field(&r, "text") == "Update to Taser 99.0.0",
                    &r,
                );
            });
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Menu(crate::menu::MenuCmd::Pick(crate::menu::Item::Update)),
            ));
        }
        369 => {
            check(
                "update-page-opens-from-the-menu",
                app.win().overlay.mode == Mode::Update,
                format!("{:?}", app.win().overlay.mode),
            );
            overlay_eval(app, "update-page-shows-the-release", UPDATE_PAGE_JS, |r| {
                let current = format!("You have {}.", env!("CARGO_PKG_VERSION"));
                check(
                    "update-page-shows-the-release",
                    field(&r, "title") == "Taser 99.0.0 is available"
                        && field(&r, "current") == current
                        && field(&r, "notes") == "Selftest release notes."
                        && field(&r, "state") == "idle",
                    &r,
                );
            });
            // The page as the real session draws it: "Update" is there only
            // when this process does not run elevated (a CI runner does).
            let elevated = crate::native::is_elevated();
            overlay_eval(app, "update-button-follows-the-sessions-elevation", UPDATE_PAGE_JS, move |r| {
                let hidden = (elevated != Some(false)).to_string();
                check(
                    "update-button-follows-the-sessions-elevation",
                    field(&r, "start_hidden") == hidden,
                    format!("elevated {elevated:?}, {r}"),
                );
            });
            // From here the session counts as not elevated, whatever it is:
            // the steps below press "Update" (see `override_elevated`).
            crate::update::page::override_elevated(Some(false));
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Update(crate::update::page::UpdateCmd::Start)));
        }
        370 => {
            check(
                "update-failure-keeps-taser-open",
                !app.quit && app.win().overlay.mode == Mode::Update,
                format!("quit {} mode {:?}", app.quit, app.win().overlay.mode),
            );
            overlay_eval(app, "update-failure-is-drawn", UPDATE_PAGE_JS, |r| {
                check(
                    "update-failure-is-drawn",
                    field(&r, "state") == "failed" && field(&r, "error") == "The download failed. Try again later.",
                    &r,
                );
            });
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Update(crate::update::page::UpdateCmd::Later)));
        }
        371 => {
            check("update-later-closes-the-page", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            settings_cmd(app, crate::settings::SettingsCmd::Updates(false));
            check("update-switch-off-is-kept", !app.settings.value.update_check, "still on");
            ui_eval(app, "update-dot-goes-with-the-switch", MENU_BUTTON_LABEL_JS, |r| {
                check("update-dot-goes-with-the-switch", r == "Menu", &r);
            });
        }
        372 => {
            crate::overlay::close(app);
            crate::menu::toggle(app);
            overlay_eval(app, "menu-has-no-update-when-switched-off", MENU_UPDATE_ITEM_JS, |r| {
                check("menu-has-no-update-when-switched-off", field(&r, "hidden") == "true", &r);
            });
        }
        373 => {
            // The switch is off (step 371): the page has nothing to offer.
            crate::overlay::close(app);
            crate::update::page::open(app);
            check(
                "update-page-needs-an-offer",
                app.win().overlay.mode != Mode::Update,
                format!("{:?}", app.win().overlay.mode),
            );
            // The switch on again, as the settings tab's command does, without
            // opening and closing a tab (its focus moves would close the update
            // page this step opens next).
            app.settings.value.update_check = true;
            crate::update::page::on_switch(app);
            crate::update::page::pretend_newer(app, "99.0.0", "Selftest release notes.");
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Menu(crate::menu::MenuCmd::Pick(crate::menu::Item::Update)),
            ));
        }
        374 => {
            // "Update", then the switch off before the (stand-in) download
            // ends: the update is told to stop.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Update(crate::update::page::UpdateCmd::Start)));
            let running = crate::update::page::view_state(app);
            settings_cmd(app, crate::settings::SettingsCmd::Updates(false));
            let after = crate::update::page::view_state(app);
            check(
                "update-switch-off-stops-the-update",
                running == ("downloading", "") && after == ("cancelling", ""),
                format!("{running:?} then {after:?}"),
            );
        }
        375 => {
            let state = crate::update::page::view_state(app);
            check(
                "update-stopped-by-the-switch-ends-cancelled",
                state == ("failed", "cancelled") && !app.quit,
                format!("{state:?} quit {}", app.quit),
            );
            check("update-switch-off-hides-the-offer", crate::update::page::offered(app).is_none(), "still offered");
        }
        376 => {
            // The switch is off (step 374): nothing is offered. The menu
            // still draws its update row if it was drawn before; pick it as
            // such a stale row would be: no page follows, and the overlay
            // must be hidden, not left up empty.
            crate::overlay::close(app);
            crate::menu::toggle(app);
            app.handle(UserEvent::Ui(
                app.win_id(),
                UiCommand::Menu(crate::menu::MenuCmd::Pick(crate::menu::Item::Update)),
            ));
            check(
                "update-row-picked-without-an-offer-hides-the-overlay",
                overlay_closed(app),
                format!("mode {:?}", app.win().overlay.mode),
            );
        }
        // Tab search (suite `tab-search`): the address bar offers the open
        // tabs. Eight pages are open, the last one (the bing page) is active.
        377 => {
            // The full run comes from `settings`, with its overlay, its
            // stand-in for the elevation and a second tab; a run of this
            // suite alone from `enter`'s state. Either way: one tab, nothing
            // asked, no overlay.
            crate::overlay::close(app);
            app.foreground = None;
            crate::update::page::override_elevated(None);
            close_extra_tabs(app);
            for (i, (page, _)) in TAB_SEARCH_PAGES.iter().enumerate() {
                if i > 0 {
                    app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
                }
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate((*page).to_string())));
            }
        }
        378 => {
            check("tab-search-pages-are-open", tab_search_ready(app), tab_summary(app));
            // A page keeps this only while it is not loaded again.
            for (_, view) in &app.win().views {
                let _ = view.evaluate_script("window.__tabSearch = 'kept'");
            }
            // Whether the engine keeps `user:pw@` in the tab's address
            // decides only what the steps below can prove, not whether they
            // pass: the list must never show it either way.
            let cred = tab_on(app, TS_CRED).map(|id| tab_url(app, id));
            log(&format!("INFO tab search: the tab opened with user:pw@ is kept as {cred:?}"));
        }
        379 => {
            // Part of an address that only the second page has, from the
            // bing page.
            suggest_type(app, "tabsrch=alpha");
        }
        380 => {
            let history_rows = app.history.list("tabsrch=alpha").0.len();
            read_suggest_list(app, "tab-search-row-is-marked-switch-to-tab", move |r| {
                let rows = suggest_rows(&r);
                check("tab-search-row-is-marked-switch-to-tab", rows.first().is_some_and(|row| row.0), &r);
                check("tab-search-row-shows-the-tabs-address", rows.first().is_some_and(|row| row.1 == TS_ALPHA), &r);
                // The page was visited, so history has a row for it too: one
                // row is left.
                check(
                    "tab-search-drops-the-history-row-of-an-offered-page",
                    history_rows == 1 && rows.len() == 1,
                    format!("{history_rows} history rows for the page; {r}"),
                );
            });
            address_key(app, "ArrowDown");
        }
        381 => {
            ui_eval(app, "tab-search-down-fills-the-tabs-address", "document.getElementById('address').value", |r| {
                check("tab-search-down-fills-the-tabs-address", r == TS_ALPHA, &r);
            });
            ui_eval(
                app,
                "tab-search-down-announces-the-tab",
                "document.getElementById('suggest-status').textContent",
                |r| {
                    // One tab row, and the search row after it.
                    check("tab-search-down-announces-the-tab", r == "Switch to tab: duckduckgo.com, 1 of 2", &r);
                },
            );
            address_key(app, "Enter");
        }
        382 => {
            let alpha = tab_on(app, TS_ALPHA);
            check(
                "tab-search-enter-makes-the-tab-active",
                alpha.is_some() && app.win().tabs.active() == alpha,
                format!("active {:?}, tab on the page {alpha:?}", app.win().tabs.active()),
            );
            check(
                "tab-search-enter-opens-no-tab",
                app.win().tabs.len() == TAB_SEARCH_PAGES.len(),
                format!("{} tabs", app.win().tabs.len()),
            );
            // The tab it was typed in did not load the address.
            let old = tab_on(app, TS_CHARLIE).and_then(|id| app.win().tabs.get(id));
            check("tab-search-enter-leaves-the-old-tab-on-its-page", old.is_some_and(|t| !t.loading), tab_summary(app));
            page_eval(app, "tab-search-enter-does-not-reload-the-tab", "String(window.__tabSearch)", |r| {
                check("tab-search-enter-does-not-reload-the-tab", r == "kept", &r);
            });
            check(
                "tab-search-enter-closes-the-list",
                overlay_closed(app),
                format!("mode {:?}", app.win().overlay.mode),
            );
        }
        383 => {
            // "domain" is in the title of four of the other pages, and in no
            // address.
            suggest_type(app, "domain");
        }
        384 => {
            read_suggest_list(app, "tab-search-matches-a-tab-by-title", |r| {
                let rows = suggest_rows(&r);
                let tabs: Vec<&(bool, &str)> = rows.iter().filter(|row| row.0).collect();
                check(
                    "tab-search-matches-a-tab-by-title",
                    !tabs.is_empty() && tabs.iter().all(|row| row.1.starts_with("https://example.")),
                    &r,
                );
                check("tab-search-offers-at-most-three-tabs", tabs.len() == 3, &r);
                check("tab-search-lists-tab-rows-first", rows.iter().take(tabs.len()).all(|row| row.0), &r);
                check("tab-search-keeps-the-list-within-eight-rows", rows.len() <= 8, &r);
            });
            suggest_type(app, "tabsrch=zulu");
        }
        385 => {
            // A click on the row, as the overlay's page reports it.
            overlay_js(
                app,
                "document.querySelector('#suggest li')?.dispatchEvent(\
                 new MouseEvent('mousedown', { button: 0, bubbles: true, cancelable: true }))",
            );
        }
        386 => {
            let zulu = tab_on(app, TS_ZULU);
            check(
                "tab-search-click-switches-to-the-tab",
                zulu.is_some() && app.win().tabs.active() == zulu && app.win().tabs.len() == TAB_SEARCH_PAGES.len(),
                tab_summary(app),
            );
            page_eval(app, "tab-search-click-does-not-reload-the-tab", "String(window.__tabSearch)", |r| {
                check("tab-search-click-does-not-reload-the-tab", r == "kept", &r);
            });
        }
        387 => {
            // The current tab's own address.
            suggest_type(app, "tabsrch=zulu");
        }
        388 => {
            // Only the page's history row (a plain one) is there.
            read_suggest_list(app, "tab-search-leaves-out-the-current-tab", |r| {
                check("tab-search-leaves-out-the-current-tab", suggest_rows(&r) == [(false, TS_ZULU)], &r);
            });
            suggest_type(app, "tabsrch=bravo");
        }
        389 => {
            read_suggest_list(app, "tab-search-counts-tabs-on-one-page-once", |r| {
                check("tab-search-counts-tabs-on-one-page-once", suggest_rows(&r) == [(true, TS_BRAVO)], &r);
            });
            // ↓ and Enter together: the list keeps them in order.
            address_key(app, "ArrowDown");
            address_key(app, "Enter");
        }
        390 => {
            let first = tab_on(app, TS_BRAVO);
            check(
                "tab-search-same-page-switches-to-the-first-tab",
                first.is_some() && app.win().tabs.active() == first,
                tab_summary(app),
            );
            if let Some(id) = tab_on(app, TS_DELTA) {
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::CloseTab(id)));
            }
        }
        391 => {
            suggest_type(app, "tabsrch=delta");
        }
        392 => {
            let closed = tab_on(app, TS_DELTA).is_none();
            read_suggest_list(app, "tab-search-leaves-out-a-closed-tab", move |r| {
                check(
                    "tab-search-leaves-out-a-closed-tab",
                    closed && suggest_rows(&r) == [(false, TS_DELTA)],
                    format!("tab closed: {closed}; {r}"),
                );
            });
            suggest_type(app, "tabsrch=echo");
        }
        393 => {
            read_suggest_list(app, "tab-search-offers-the-tab-before-it-closes", |r| {
                check("tab-search-offers-the-tab-before-it-closes", suggest_rows(&r) == [(true, TS_ECHO)], &r);
            });
            remember("tab-search-current", app.win().tabs.active().map_or(-1, |id| id as i64));
            // The list is up; its tab goes away.
            if let Some(id) = tab_on(app, TS_ECHO) {
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::CloseTab(id)));
            }
        }
        394 => {
            address_key(app, "ArrowDown");
            address_key(app, "Enter");
        }
        395 => {
            let (active, was) = (app.win().tabs.active(), recall("tab-search-current"));
            check(
                "tab-search-closed-tab-row-loads-its-address",
                same_page(&active_url(app), TS_ECHO) && active.is_some_and(|id| id as i64 == was),
                format!("active {active:?} (was {was}): {}", tab_summary(app)),
            );
            check(
                "tab-search-closed-tab-row-opens-no-tab",
                app.win().tabs.len() == TAB_SEARCH_PAGES.len() - 2,
                format!("{} tabs", app.win().tabs.len()),
            );
            // The address of the tab that has `user:pw@` in it.
            suggest_type(app, "tabsrch=cred");
        }
        396 => {
            read_suggest_list(app, "tab-search-shows-no-credentials", |r| {
                check(
                    "tab-search-shows-no-credentials",
                    suggest_rows(&r) == [(true, "https://httpbin.org/?tabsrch=cred")],
                    &r,
                );
            });
            suggest_type(app, "user:pw@httpbin.org");
        }
        397 => {
            read_suggest_list(app, "tab-search-does-not-match-a-password", |r| {
                check("tab-search-does-not-match-a-password", !suggest_rows(&r).iter().any(|row| row.0), &r);
            });
            suggest_type(app, "dom");
        }
        398 => {
            read_suggest_list(app, "tab-search-matches-titles-from-three-characters", |r| {
                let rows = suggest_rows(&r);
                check(
                    "tab-search-matches-titles-from-three-characters",
                    rows.iter().any(|row| row.0)
                        && rows.iter().filter(|row| row.0).all(|row| row.1.starts_with("https://example.")),
                    &r,
                );
            });
            suggest_type(app, "do");
        }
        399 => {
            read_suggest_list(app, "tab-search-ignores-titles-for-two-characters", |r| {
                check("tab-search-ignores-titles-for-two-characters", !suggest_rows(&r).iter().any(|row| row.0), &r);
            });
            // Two tabs are left; the next suite's first step closes them.
            let extra: Vec<TabId> = app.win().tabs.ids().skip(2).collect();
            for id in extra {
                app.close_tab(id, true);
            }
        }
        // Turkish (suite `language`): the language setting switches the
        // strip, the overlay, the settings page, error pages and new tab pages
        // at once. A self-test build says Windows is English (`settings::
        // WINDOWS_LANGUAGE`), so the runner's own language changes nothing.
        //
        // A step that picks a language does it in a step of its own, once the
        // scripts that read the page are answered (its gate): the change drops
        // the overlay, and a script still running in it would end as an error.
        400 => {
            // The tab search's list and tabs may be left; the suite starts
            // from one tab and no overlay (`enter`'s state).
            crate::overlay::close(app);
            close_extra_tabs(app);
            // The settings page closes when Taser is not in front: say it is
            // (as the update steps do), to the end of the suite.
            app.foreground = Some(true);
            let windows = crate::native::ui_language();
            check("language-windows-ui-language-is-read", windows != 0, format!("{windows:#06x}"));
            let s = &app.settings.value;
            check(
                "language-starts-in-english-whatever-windows-says",
                crate::i18n::current() == crate::i18n::Language::English
                    && s.language == crate::settings::LanguageChoice::System,
                format!("{:?} {:?}", crate::i18n::current(), s.language),
            );
        }
        401 => {
            // Opened a moment after the tabs closed, at the section the
            // language is chosen in.
            crate::settings::open(app, Some(crate::settings::Section::Languages));
        }
        402 => {
            settings_eval(app, "language-page-is-english-as-windows-is", &language_settings_js(), |r| {
                check(
                    "language-page-is-english-as-windows-is",
                    field(&r, "title") == "Settings" && field(&r, "checked") == "system" && field(&r, "lang") == "en",
                    &r,
                );
                let texts = texts_of(&r);
                check(
                    "language-choices-are-named-in-their-own-language",
                    ["Same as Windows", "English", "Türkçe"].iter().all(|t| texts.contains(t)),
                    &r,
                );
            });
        }
        403 => settings_click(app, "input[name=s-language][value=tr]"),
        404 => {
            let s = &app.settings.value;
            check(
                "language-turkish-is-in-use-and-saved",
                crate::i18n::current() == crate::i18n::Language::Turkish
                    && s.language == crate::settings::LanguageChoice::Turkish
                    && settings_file().contains(r#""language":"tr""#),
                format!("{:?} {:?}; file: {}", crate::i18n::current(), s.language, settings_file()),
            );
            let state = settings_state(app);
            check(
                "language-settings-tab-is-retitled-in-turkish",
                app.win()
                    .tabs
                    .settings_tab()
                    .and_then(|id| app.win().tabs.get(id))
                    .is_some_and(|t| t.title == "Ayarlar"),
                tab_summary(app),
            );
            settings_eval(app, "language-settings-page-is-back-in-turkish", &language_settings_js(), move |r| {
                check(
                    "language-settings-page-is-back-in-turkish",
                    field(&r, "title") == "Ayarlar"
                        && field(&r, "lang") == "tr"
                        && field(&r, "checked") == "tr"
                        && field(&r, "status") == "Dil değiştirildi."
                        && field(&r, "focus") == "s-language/tr",
                    format!("{state};{r}"),
                );
                let left = left_over(
                    &texts_of(&r),
                    OVERLAY_KEYS,
                    crate::i18n::Language::English,
                    crate::i18n::Language::Turkish,
                );
                check("language-settings-page-has-no-english-left", left.is_empty(), format!("{left:?}"));
            });
            ui_eval(app, "language-strip-is-reloaded-in-turkish", &language_strip_js(), |r| {
                check(
                    "language-strip-is-reloaded-in-turkish",
                    field(&r, "lang") == "tr"
                        && field(&r, "tip") == "Yeni sekme (Ctrl+T)"
                        && field(&r, "ph") == "Arayın veya adres girin"
                        && field(&r, "menu") == "Menü",
                    &r,
                );
                let left = left_over(
                    &texts_of(&r),
                    STRIP_KEYS,
                    crate::i18n::Language::English,
                    crate::i18n::Language::Turkish,
                );
                check("language-strip-has-no-english-left", left.is_empty(), format!("{left:?}"));
            });
        }
        // (The scripts above are answered; the overlay may close now.)
        405 => {
            // The settings tab closes: the steps below work on the page.
            close_settings(app);
            crate::overlay::close(app);
            crate::menu::toggle(app);
        }
        406 => {
            overlay_eval(app, "language-menu-is-in-turkish", &language_menu_js(), |r| {
                check(
                    "language-menu-is-in-turkish",
                    field(&r, "zoom") == "%100"
                        && field(&r, "zlabel") == "Yakınlaştırma yüzde 100, sıfırla"
                        && field(&r, "pin") == "Sekmeyi sabitle"
                        && field(&r, "settings") == "Ayarlar"
                        && field(&r, "history") == "Geçmiş",
                    &r,
                );
            });
        }
        407 => {
            crate::overlay::close(app);
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(ERROR_URL.into())));
        }
        408 => {
            page_eval(app, "language-error-page-is-in-turkish", ERROR_PAGE_JS, |r| {
                check(
                    "language-error-page-is-in-turkish",
                    error_page_in(&r, "Bu siteye ulaşılamıyor")
                        && field(&r, "retry") == "Yeniden dene"
                        && field(&r, "lang") == "tr"
                        && field(&r, "edge") == "false",
                    &r,
                );
            });
            check(
                "language-error-page-gives-the-tab-a-turkish-title",
                active_title(app) == "Bu siteye ulaşılamıyor",
                active_title(app),
            );
            page_eval(app, "language-error-page-has-no-english-left", ERROR_TEXTS_JS, |r| {
                let left = left_over(
                    &texts_of(&r),
                    &["error."],
                    crate::i18n::Language::English,
                    crate::i18n::Language::Turkish,
                );
                check("language-error-page-has-no-english-left", left.is_empty(), format!("{left:?} in {r}"));
            });
        }
        409 => app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab)),
        410 => {
            page_eval(app, "language-new-tab-page-is-in-turkish", &language_newtab_js(), |r| {
                // The lists' headings appear when there is something to list.
                let headings = field(&r, "h2");
                check(
                    "language-new-tab-page-is-in-turkish",
                    field(&r, "lang") == "tr"
                        && field(&r, "label") == "Arayın veya adres girin"
                        && headings
                            .split('|')
                            .all(|h| h.is_empty() || h == "En çok ziyaret edilenler" || h == "Yer imleri"),
                    &r,
                );
            });
            crate::settings::open(app, Some(crate::settings::Section::Languages));
        }
        411 => {
            settings_eval(app, "language-choice-is-there-when-the-page-opens-again", &language_settings_js(), |r| {
                check(
                    "language-choice-is-there-when-the-page-opens-again",
                    field(&r, "title") == "Ayarlar" && field(&r, "checked") == "tr",
                    &r,
                );
            });
        }
        412 => settings_click(app, "input[name=s-language][value=en]"),
        413 => {
            use crate::i18n::Language::{English, Turkish};
            let s = &app.settings.value;
            check(
                "language-english-comes-back-and-is-saved",
                crate::i18n::current() == English
                    && s.language == crate::settings::LanguageChoice::English
                    && settings_file().contains(r#""language":"en""#),
                format!("{:?} {:?}; file: {}", crate::i18n::current(), s.language, settings_file()),
            );
            let state = settings_state(app);
            check(
                "language-settings-tab-is-retitled-in-english",
                app.win()
                    .tabs
                    .settings_tab()
                    .and_then(|id| app.win().tabs.get(id))
                    .is_some_and(|t| t.title == "Settings"),
                tab_summary(app),
            );
            settings_eval(app, "language-settings-page-is-english-again", &language_settings_js(), move |r| {
                check(
                    "language-settings-page-is-english-again",
                    field(&r, "lang") == "en"
                        && field(&r, "status") == "Language changed."
                        && field(&r, "focus") == "s-language/en",
                    format!("{state};{r}"),
                );
                let left = left_over(&texts_of(&r), OVERLAY_KEYS, Turkish, English);
                check("language-settings-page-has-no-turkish-left", left.is_empty(), format!("{left:?}"));
            });
            ui_eval(app, "language-strip-is-english-again", &language_strip_js(), |r| {
                check(
                    "language-strip-is-english-again",
                    field(&r, "lang") == "en" && field(&r, "tip") == "New tab (Ctrl+T)" && field(&r, "menu") == "Menu",
                    &r,
                );
                let left = left_over(&texts_of(&r), STRIP_KEYS, Turkish, English);
                check("language-strip-has-no-turkish-left", left.is_empty(), format!("{left:?}"));
            });
            // The new tab page that was open went back too, without a reload
            // (the tab after the error page's; the settings tab is the last).
            eval(
                app.win().tabs.nth(1).and_then(|id| app.view(id)),
                "language-open-new-tab-page-follows-the-change",
                &language_newtab_js(),
                |r| {
                    check(
                        "language-open-new-tab-page-follows-the-change",
                        field(&r, "lang") == "en" && field(&r, "label") == "Search or enter address",
                        &r,
                    );
                },
            );
            // "Same as Windows" asks Windows, which is Turkish from here.
            crate::settings::WINDOWS_LANGUAGE.store(WINDOWS_TURKISH, Ordering::Relaxed);
        }
        414 => settings_click(app, "input[name=s-language][value=system]"),
        415 => {
            let s = &app.settings.value;
            check(
                "language-same-as-windows-follows-windows",
                crate::i18n::current() == crate::i18n::Language::Turkish
                    && s.language == crate::settings::LanguageChoice::System
                    && settings_file().contains(r#""language":"system""#),
                format!("{:?} {:?}; file: {}", crate::i18n::current(), s.language, settings_file()),
            );
            // An explicit choice beats Windows' own: Windows stays Turkish.
            settings_click(app, "input[name=s-language][value=en]");
        }
        416 => {
            check(
                "language-a-choice-beats-windows-language",
                crate::i18n::current() == crate::i18n::Language::English
                    && crate::settings::WINDOWS_LANGUAGE.load(Ordering::Relaxed) == WINDOWS_TURKISH
                    && settings_file().contains(r#""language":"en""#),
                format!("{:?}; file: {}", crate::i18n::current(), settings_file()),
            );
            crate::settings::WINDOWS_LANGUAGE.store(WINDOWS_ENGLISH, Ordering::Relaxed);
        }
        // Pause, resume and cancel of a real download (suite `downloads`): the
        // counts of the strip (`downloads::Downloads`) follow what WebView2
        // reports for the download operation, which the steps drive as the
        // flyout's buttons do. A paused download is not running and is no
        // failure; a cancelled one is counted as stopped (`step`).
        417 => {
            crate::overlay::close(app);
            app.foreground = None;
            // The suite starts from one tab (the language steps leave two).
            close_extra_tabs(app);
            for (key, count) in [
                ("dl-started", app.downloads.started),
                ("dl-completed", app.downloads.completed),
                ("dl-failed", app.downloads.failed),
            ] {
                remember(key, i64::from(count));
            }
            // Into the self-test's own folder, whatever the settings say.
            let folder = dir().join("dl");
            let _ = std::fs::create_dir_all(&folder);
            if let Some(view) = app.content_view() {
                crate::native::set_download_folder(view, &folder.to_string_lossy());
            }
            let port = serve_slow_attachment();
            check("slow-download-server-started", port.is_some(), "no local port");
            if let Some(port) = port {
                app.handle(UserEvent::Ui(
                    app.win_id(),
                    UiCommand::Navigate(format!("http://127.0.0.1:{port}/xb-slow.bin")),
                ));
            }
        }
        418 => {
            let (started, active, completed, failed) = downloads_since(app);
            check(
                "slow-download-starts-and-counts-as-running",
                started == 1 && active == 1 && completed == 0 && failed == 0,
                format!("started {started}, running {active}, completed {completed}, failed {failed}"),
            );
            let progress = crate::native::download_progress();
            check(
                "slow-download-is-in-flight-when-it-is-paused",
                progress.is_some_and(|(got, total)| got > 0 && got < total),
                format!("{progress:?}"),
            );
            ui_eval(app, "strip-shows-a-running-download-as-busy", DOWNLOADS_BUSY_JS, |r| {
                check("strip-shows-a-running-download-as-busy", r == "true", &r);
            });
            let accepted = crate::native::control_download(crate::native::DownloadAction::Pause);
            check("download-pause-is-accepted-by-webview2", accepted, "refused or no download");
        }
        419 => {
            let (started, active, completed, failed) = downloads_since(app);
            check(
                "download-pause-stops-counting-it-as-running",
                started == 1 && active == 0,
                format!("started {started}, running {active}"),
            );
            check(
                "download-pause-is-not-counted-as-a-failure",
                completed == 0 && failed == 0,
                format!("completed {completed}, failed {failed}"),
            );
            ui_eval(app, "strip-shows-a-paused-download-as-not-busy", DOWNLOADS_IDLE_JS, |r| {
                check("strip-shows-a-paused-download-as-not-busy", r == "true", &r);
            });
            let got = crate::native::download_progress().map_or(-1, |(got, _)| got);
            remember("dl-paused-bytes", got);
            let accepted = crate::native::control_download(crate::native::DownloadAction::Resume);
            check("download-resume-is-accepted-by-webview2", accepted, "refused or no download");
        }
        420 => {
            let (started, active, completed, failed) = downloads_since(app);
            check(
                "download-resume-counts-it-as-running-again-without-a-new-start",
                started == 1 && active == 1,
                format!("started {started}, running {active}"),
            );
            check(
                "download-resume-is-not-counted-as-an-end",
                completed == 0 && failed == 0,
                format!("completed {completed}, failed {failed}"),
            );
            let got = crate::native::download_progress().map_or(-1, |(got, _)| got);
            check(
                "download-resume-receives-more-bytes",
                got > recall("dl-paused-bytes"),
                format!("{got} bytes, {} when paused", recall("dl-paused-bytes")),
            );
            ui_eval(app, "strip-shows-a-resumed-download-as-busy", DOWNLOADS_BUSY_JS, |r| {
                check("strip-shows-a-resumed-download-as-busy", r == "true", &r);
            });
            let accepted = crate::native::control_download(crate::native::DownloadAction::Cancel);
            check("download-cancel-is-accepted-by-webview2", accepted, "refused or no download");
        }
        421 => {
            let (started, active, completed, failed) = downloads_since(app);
            check(
                "download-cancel-stops-it-running",
                started == 1 && active == 0,
                format!("started {started}, running {active}"),
            );
            // A cancel counts as stopped, as it did before pauses were told apart.
            check(
                "download-cancel-is-counted-as-stopped-not-completed",
                completed == 0 && failed == 1,
                format!("completed {completed}, failed {failed}"),
            );
            ui_eval(app, "strip-shows-no-busy-download-after-a-cancel", DOWNLOADS_IDLE_JS, |r| {
                check("strip-shows-no-busy-download-after-a-cancel", r == "true", &r);
            });
            // A cancelled download may leave WebView2's flyout open: close it,
            // and leave two tabs for the next suite.
            if app.active_view().is_some_and(crate::native::downloads_open) {
                crate::downloads::toggle_flyout(app);
            }
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
        }
        501..=515 => popups_step(app, n),
        516 | 517 => tab_hit_step(app, n),
        518..=535 => address_bar_step(app, n),
        536..=548 => settings_tab_step(app, n),
        549..=573 => tab_sleep_step(app, n),
        574..=607 => close_zoom_save_step(app, n),
        608..=631 => pip_step(app, n),
        632..=653 => reader_step(app, n),
        654..=669 => signin_sites_step(app, n),
        670..=700 => tab_groups_step(app, n),
        701..=721 => recently_closed_step(app, n),
        FINAL_STEP => {
            app.wins.select(WinId::FIRST);
            crate::overlay::close(app);
            app.foreground = None;
            // The steps above left two tabs: close one, then the last.
            app.handle(UserEvent::Shortcut(here(app), Shortcut::CloseTab));
            check("only-the-first-tab-is-left", app.win().tabs.len() == 1 && !app.quit, app.win().tabs.len());
            app.handle(UserEvent::Shortcut(here(app), Shortcut::CloseTab));
            check("last-tab-close-quits", app.quit, "app still running");
            finish_run();
        }
        422..=448 => windows_step(app, n),
        449..=475 => download_list_step(app, n),
        476..=495 => private_window_step(app, n),
        496..=500 => newtab_icons_step(app, n),
        _ => {}
    }
}

/// What the test hosts' servers answered, counted by scheme and name (the
/// log's way to show that the pages came from them).
fn log_test_host_requests() {
    let mut counts = std::collections::BTreeMap::<String, u32>::new();
    for line in crate::testhosts::seen() {
        let mut parts = line.split(' ');
        let key = format!("{} {}", parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        *counts.entry(key).or_default() += 1;
    }
    log(&format!("INFO test host requests (scheme host: count): {counts:?}"));
    log(&format!("INFO test host connections refused at the limit: {}", crate::testhosts::refused()));
}

/// The menu button's accessible name (it says when an update is out).
const MENU_BUTTON_LABEL_JS: &str = "document.getElementById('menu-btn').getAttribute('aria-label')";

/// The menu's update row: `hidden` and its `text`.
const MENU_UPDATE_ITEM_JS: &str =
    "(() => { const b = document.getElementById('m-update'); return `hidden=${b.hidden};text=${b.textContent}`; })()";

/// The update page: its `title`, `current` line, `notes`, `state`, the
/// failure line (`error`) and whether "Update" is hidden (`start_hidden`).
const UPDATE_PAGE_JS: &str = "(() => { const g = (id) => document.getElementById(id); \
    return `title=${g('u-title').textContent};current=${g('u-current').textContent};notes=${g('u-notes').textContent};\
state=${g('update').dataset.state};error=${g('u-error').textContent};start_hidden=${g('u-start').hidden}`; })()";

/// The update service, as the fake store answers it (`cws::UPDATE_SERVICE`).
const STORE_URL: &str = "https://clients2.google.com/service/update2/crx";

/// File names that take every folder name an unpacked 1.5 could go to
/// (`webstore::unpack_to`), so its install fails.
fn update_blockers() -> Vec<String> {
    std::iter::once("1.5".to_owned()).chain((2..=9).map(|n| format!("1.5_{n}"))).collect()
}

/// The update steps' extension: its id, and `(version, sha256 hex, size)`
/// of each package the fake store holds.
type UpdateFixture = (String, Vec<(String, String, usize)>);

thread_local! {
    static UPDATES: std::cell::RefCell<Option<UpdateFixture>> = const { std::cell::RefCell::new(None) };
}

fn update_id() -> String {
    UPDATES.with(|u| u.borrow().as_ref().map(|(id, _)| id.clone()).unwrap_or_default())
}

/// Where the fake store keeps the update steps' package of `version`.
fn update_codebase(version: &str) -> String {
    format!("https://fake.example/xb-update-{version}.crx")
}

/// Makes the fake update service offer `version` of extension `id`, with
/// the package's own hash unless `hash` says otherwise.
fn serve_update_check(id: &str, version: &str, hash: Option<&str>) {
    let (sum, size) = UPDATES.with(|u| {
        let u = u.borrow();
        let found = u.as_ref().and_then(|(_, s)| s.iter().find(|(v, ..)| v == version).cloned());
        found.map(|(_, h, n)| (h, n)).unwrap_or_default()
    });
    let hash = hash.unwrap_or(&sum);
    let codebase = update_codebase(version);
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><gupdate xmlns="http://www.google.com/update2/response" protocol="2.0" server="prod"><app appid="{id}" status="ok"><updatecheck codebase="{codebase}" hash_sha256="{hash}" size="{size}" status="ok" version="{version}"/></app></gupdate>"#
    );
    crate::webstore::fake::serve(&format!("{STORE_URL}?response=updatecheck"), 200, xml.into_bytes());
}

/// The self-test extension (test-assets/selftest-ext), written out by the run.
const EXT_MANIFEST: &str = include_str!("../test-assets/selftest-ext/manifest.json");
const EXT_RULES: &str = include_str!("../test-assets/selftest-ext/rules.json");
const EXT_CS: &str = include_str!("../test-assets/selftest-ext/cs.js");
const EXT_POPUP_HTML: &str = include_str!("../test-assets/selftest-ext/popup.html");
const EXT_POPUP_JS: &str = include_str!("../test-assets/selftest-ext/popup.js");
const EXT_OPTIONS_HTML: &str = include_str!("../test-assets/selftest-ext/options.html");
const EXT_FRAME_HTML: &str = include_str!("../test-assets/selftest-ext/frame.html");
/// The last error the Extensions page is given to show (update steps).
const EXT_LAST_ERROR: &str = "The extension package could not be verified (self-test).";
/// Adds a frame with `frame.html` over the whole popup, once the popup's
/// page is parsed (a script queued during its load runs before `body`).
const EXT_FRAME_ADD_JS: &str = "(() => { const add = () => document.body.insertAdjacentHTML('beforeend', \
  '<iframe src=\"frame.html\" title=\"frame\" style=\"position:fixed;inset:0;width:100%;height:100%;border:0\"></iframe>'); \
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', add); else add(); return 1; })()";
/// The popup's frame and its mail link, as laid out.
const EXT_FRAME_JS: &str = "(() => { const f = document.querySelector('iframe'), d = f && f.contentDocument, a = d && d.getElementById('m'), \
  r = a && a.getBoundingClientRect(); return `frame=${!!f};link=${!!a};w=${r ? r.width : 0};h=${r ? r.height : 0};src=${f ? f.src : ''}`; })()";
/// Its id, as Chrome derives it from the manifest's key.
const EXT_ID: &str = "mmbkafeccnpmgicaldnppdljpaogpjdm";

/// Writes the self-test extension into `dir`, as `version`. Without
/// `popup` its manifest declares no `action`: the strip's extensions button
/// then stays hidden, as it is for the steps before 258 (the tab strip's
/// width checks).
fn write_test_extension(dir: &std::path::Path, version: &str, popup: bool) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut manifest = EXT_MANIFEST.replace("\"version\": \"1.0\"", &format!("\"version\": \"{version}\""));
    if !popup {
        manifest = manifest.replace(
            "  \"action\": { \"default_popup\": \"popup.html\" },
",
            "",
        );
    }
    std::fs::write(dir.join("manifest.json"), manifest)?;
    std::fs::write(dir.join("rules.json"), EXT_RULES)?;
    std::fs::write(dir.join("popup.html"), EXT_POPUP_HTML)?;
    std::fs::write(dir.join("popup.js"), EXT_POPUP_JS)?;
    std::fs::write(dir.join("options.html"), EXT_OPTIONS_HTML)?;
    std::fs::write(dir.join("frame.html"), EXT_FRAME_HTML)?;
    std::fs::write(dir.join("cs.js"), EXT_CS)
}

/// Half-written folders under the extensions folder, as an interrupted
/// unpack, update or remove leaves them.
fn ext_leftovers() -> [String; 3] {
    [".selftest.unpack-1-0".into(), format!("{EXT_ID}/0.9.tmp"), format!(".{EXT_ID}.removed-1")]
}

/// Gives the start something to reconcile: the extension recorded at 1.0
/// next to two bad entries (WebView2 may not have it: the last run removed
/// it), and leftovers to sweep.
fn plant_extensions(profile: &std::path::Path) {
    let root = profile.join(crate::extensions::DIR);
    let _ = std::fs::remove_dir_all(&root);
    let v1 = root.join(EXT_ID).join("1.0");
    let _ = write_test_extension(&v1, "1.0", false);
    for l in ext_leftovers() {
        let _ = write_test_extension(&root.join(l), "0.9", false);
    }
    let dir = v1.to_string_lossy();
    let file = serde_json::json!({ "v": 1, "items": [
        { "id": 7, "dir": dir },
        { "id": "not an id", "dir": dir, "source": "unpacked" },
        { "id": EXT_ID, "dir": dir, "source": "unpacked", "version": "1.0", "name": "XB Selftest", "enabled": true, "installed": 1 },
    ]});
    let _ = std::fs::write(profile.join(crate::extensions::FILE), file.to_string());
}

fn read_text(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// How the operation remembered under `key` ended.
fn ext_outcome(app: &App, key: &'static str) -> Option<Result<String, String>> {
    app.extensions.outcome(recall(key) as u64).cloned()
}

/// Checks that only the two built-ins are in the profile of `view` (the UI
/// strip's or the overlay's).
fn ui_profile_only_builtins(view: Option<&wry::WebView>, name: &'static str) {
    let Some(v) = view else { return check(name, false, "no webview") };
    crate::native::list_extensions(v, move |r| {
        let ids = r.map(|all| {
            let mut ids: Vec<_> = all.into_iter().map(|e| e.id).collect();
            ids.sort();
            ids
        });
        let mut want: Vec<String> = crate::extensions::BUILTIN.iter().map(|s| s.to_string()).collect();
        want.sort();
        check(name, ids.as_ref() == Ok(&want), format!("{ids:?}"));
    });
}

/// Checks the extension's state after a `set_enabled`.
fn ext_state_check(app: &App, name: &'static str, on: bool) {
    let outcome = ext_outcome(app, "ext-op");
    let rec = app.extensions.records().iter().find(|e| e.id == EXT_ID).map(|e| e.enabled);
    let listed = app.extensions.list().iter().find(|l| l.id == EXT_ID).map(|l| l.enabled);
    check(
        name,
        outcome == Some(Ok(EXT_ID.to_string())) && rec == Some(on) && listed == Some(on),
        format!("outcome {outcome:?}, record {rec:?}, listed {listed:?}"),
    );
}

/// The extension's row on the Extensions page.
const EXT_ROW_JS: &str = "(() => { const li = document.querySelectorAll('#x-list li'); const r = li[0]; if (!r) return `rows=0`; const sw = r.querySelector('[data-ctl=\"switch\"]'); const op = r.querySelector('[data-ctl=\"options\"]'); const st = r.querySelector('[role=\"status\"]'); return `rows=${li.length};id=${r.dataset.id};text=${r.textContent};on=${sw.checked};role=${sw.getAttribute('role')};label=${sw.getAttribute('aria-label')};options=${!op.disabled};busy=${r.hasAttribute('aria-busy')};state=${st ? st.textContent : ''};focus=${document.activeElement.dataset.ctl};empty=${document.getElementById('x-empty').hidden}`; })()";

/// Checks the extension's state after the page's switch: no operation left
/// waiting, and the tabs' list of extension pages follows.
fn ext_page_state_check(app: &App, name: &'static str, on: bool) {
    let rec = app.extensions.records().iter().find(|e| e.id == EXT_ID).map(|e| e.enabled);
    let listed = app.extensions.list().iter().find(|l| l.id == EXT_ID).map(|l| l.enabled);
    let allowed = crate::ext_ui::allowed();
    check(
        name,
        rec == Some(on)
            && listed == Some(on)
            && allowed.iter().any(|a| a == EXT_ID) == on
            && app.win().overlay.mode == Mode::Extensions,
        format!("record {rec:?}, listed {listed:?}, allowed {allowed:?}, mode {:?}", app.win().overlay.mode),
    );
}

/// Loads the ad page, round `n`.
fn ext_load(app: &mut App, n: u32) {
    let port = recall("ext-port");
    app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(format!("http://127.0.0.1:{port}/ext?n={n}"))));
}

/// Checks round `n` of the ad page: with the extension on, the ad script
/// never reached the server and the content script marked the page; off,
/// the ad script ran and nothing marked the page.
fn ext_page_check(app: &App, n: u32, on: bool) {
    let hits = ext_hits();
    let (ok, ad) = (format!("/xb-ok.js?n={n}"), format!("/xb-ad.js?n={n}"));
    let (got_ok, got_ad) = (hits.contains(&ok), hits.contains(&ad));
    let name = match n {
        1 => "ext-rule-blocks-the-ad-script",
        2 => "ext-disabled-lets-the-ad-script-through",
        _ => "ext-enabled-again-blocks-it-again",
    };
    check(name, got_ok && got_ad != on, format!("ok {got_ok}, ad {got_ad}, hits {hits:?}"));
    let page = match n {
        1 => "ext-page-marked-and-ad-not-run",
        2 => "ext-page-unmarked-and-ad-run",
        _ => "ext-page-marked-and-ad-not-run-again",
    };
    page_eval(
        app,
        page,
        "(() => { const d = document.documentElement.dataset; return `ext=${d.xbext || ''};ok=${d.ok || ''};ad=${d.ad || ''};url=${location.href}`; })()",
        move |r| {
            let mark = if on { "1" } else { "" };
            let want_ad = if on { "" } else { "1" };
            check(
                page,
                field(&r, "ext") == mark
                    && field(&r, "ok") == "1"
                    && field(&r, "ad") == want_ad
                    && field(&r, "url").ends_with(&format!("n={n}")),
                &r,
            );
        },
    );
}

/// Request paths the ad page's server has seen.
static EXT_HITS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn ext_hits() -> Vec<String> {
    EXT_HITS.lock().unwrap().clone()
}

/// Serves the ad page on a free loopback port until the process ends:
/// `/ext?<q>` loads `/xb-ok.js?<q>` and `/xb-ad.js?<q>`, each of which marks
/// the page; every request path is recorded. Nothing is cached.
fn serve_ext_page() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    serve_each(listener, |mut stream| {
        use std::io::Read;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut buf = [0u8; 4096];
        let n = stream.read(&mut buf).unwrap_or(0);
        let head = String::from_utf8_lossy(&buf[..n]);
        let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
        EXT_HITS.lock().unwrap().push(path.clone());
        let query = path.split_once('?').map_or("", |(_, q)| q);
        let (kind, body) = if path.starts_with("/ext") {
            (
                "text/html",
                format!(
                    "<!doctype html><title>Ext</title><script src=\"/xb-ok.js?{query}\"></script><script src=\"/xb-ad.js?{query}\"></script><body>ext</body>"
                ),
            )
        } else if path.starts_with("/xb-ok.js") {
            ("text/javascript", "document.documentElement.dataset.ok = '1';".to_string())
        } else if path.starts_with("/xb-ad.js") {
            ("text/javascript", "document.documentElement.dataset.ad = '1';".to_string())
        } else {
            ("text/plain", String::new())
        };
        let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    Ok(port)
}

/// What the served download contains.
const DOWNLOAD_BODY: &str = "taser download test
";

/// A local server on 127.0.0.1 that answers every request with a small file
/// as an attachment (the download of steps 202 and 203; `serve_slow_attachment`
/// serves the one that is paused, resumed and cancelled). Nothing is fetched
/// from the internet and the file is never opened. Returns its port.
fn serve_attachment() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    serve_each(listener, |mut s| {
        use std::io::Read as _;
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = s.read(&mut [0u8; 2048]);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
             Content-Disposition: attachment; filename=\"xb-test.txt\"\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            DOWNLOAD_BODY.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(DOWNLOAD_BODY.as_bytes());
    });
    Some(port)
}

/// How many bytes `serve_slow_attachment` promises: far more than it sends
/// while a step runs, so the download is still in flight when it is paused,
/// resumed and cancelled.
const SLOW_DOWNLOAD_LEN: usize = 64 * 1024 * 1024;

/// A local server on 127.0.0.1 that answers every request with a large file
/// as an attachment and sends it slowly (32 KiB every 25 ms, about 1.3 MB/s),
/// so a download of it can be paused, resumed and cancelled. A cancelled one
/// closes the connection and ends the sending; a stalled one (paused) times
/// out after a minute. Nothing is fetched from the internet. Returns its port.
fn serve_slow_attachment() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    serve_each(listener, |mut s| {
        use std::io::Read as _;
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = s.set_write_timeout(Some(Duration::from_secs(60)));
        // A spare connection WebView2 opens and sends nothing on gets nothing.
        if !matches!(s.read(&mut [0u8; 2048]), Ok(n) if n > 0) {
            return;
        }
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
             Content-Disposition: attachment; filename=\"xb-slow.bin\"\r\n\
             Content-Length: {SLOW_DOWNLOAD_LEN}\r\nConnection: close\r\n\r\n"
        );
        if s.write_all(head.as_bytes()).is_err() {
            return;
        }
        let chunk = [0x5a_u8; 32 * 1024];
        let mut sent = 0;
        while sent < SLOW_DOWNLOAD_LEN && s.write_all(&chunk).is_ok() {
            sent += chunk.len();
            std::thread::sleep(Duration::from_millis(25));
        }
    });
    Some(port)
}

/// JS that sends a key-down to the overlay page.
fn key_js(key: &str) -> String {
    format!(
        "document.dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', bubbles: true, cancelable: true }}));"
    )
}

/// The history list by keyboard, in the overlay page, from synthetic
/// key-downs and `activeElement` (the list is open with at least three rows
/// and the search box has the focus; it has again when this is done):
/// `down1`, `down2`, `up1` are the index of the row with the focus after ↓, ↓,
/// ↑ from the search box and `up2` is the id of what has it after ↑ again;
/// `sent` is what Enter in the search box reports to Rust (the page's
/// `window.chrome.webview.postMessage` is stood in for while it does, so the
/// row is not really opened); `wrap_end`, `wrap_start` and `mid_prevented` are
/// where Tab at the last stop, Shift+Tab at the first and Tab in the middle go;
/// the `desc` ones are the question's text and what each button of the
/// confirm row is described by.
const HISTORY_KEYS_JS: &str = "(() => { const g = (id) => document.getElementById(id), s = g('h-search'); \
  const key = (el, k, more) => { const e = new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true, ...more }); el.dispatchEvent(e); return e; }; \
  const rows = () => [...document.querySelectorAll('#h-scroll button[data-open]')]; const at = () => rows().indexOf(document.activeElement); \
  const o = []; s.focus(); \
  key(s, 'ArrowDown'); o.push(`down1=${at()}`); key(document.activeElement, 'ArrowDown'); o.push(`down2=${at()}`); \
  key(document.activeElement, 'ArrowUp'); o.push(`up1=${at()}`); key(document.activeElement, 'ArrowUp'); o.push(`up2=${document.activeElement.id}`); \
  const wv = window.chrome.webview, real = wv.postMessage, sent = []; \
  try { wv.postMessage = (m) => sent.push(m); } catch (e) {} \
  if (wv.postMessage === real) { o.push('sent=not-replaced'); } else { key(s, 'Enter'); o.push(`sent=${sent.join('|')}`); wv.postMessage = real; } \
  g('h-clear').focus(); o.push(`wrap_end=${key(g('h-clear'), 'Tab').defaultPrevented}/${document.activeElement.id}`); \
  o.push(`wrap_start=${key(s, 'Tab', { shiftKey: true }).defaultPrevented}/${document.activeElement.id}`); \
  s.focus(); o.push(`mid_prevented=${key(s, 'Tab').defaultPrevented}`); \
  g('h-delete-all').click(); const no = g('h-no'), yes = g('h-yes'); \
  const said = (b) => { const d = g(b.getAttribute('aria-describedby') || ''); return d ? d.textContent : ''; }; \
  o.push(`desc_no=${said(no)}`, `desc_yes=${said(yes)}`, `desc_focus=${document.activeElement === no}`); \
  no.click(); s.focus(); o.push(`desc_closed=${g('h-confirm').hidden}`); \
  return o.join(';'); })()";

/// The history list's keys, Tab and confirm row (step 160).
fn history_keyboard_checks(app: &App) {
    overlay_eval(app, "history-keys", HISTORY_KEYS_JS, |r| {
        check(
            "history-arrows-walk-the-rows",
            field(&r, "down1") == "0"
                && field(&r, "down2") == "1"
                && field(&r, "up1") == "0"
                && field(&r, "up2") == "h-search",
            &r,
        );
        let sent = field(&r, "sent");
        check(
            "history-enter-in-search-opens-the-first-row",
            sent.strip_prefix("ov-open:").is_some_and(|rest| rest.ends_with(":0") && !rest.contains('|')),
            &r,
        );
        check(
            "history-tab-wraps-and-only-at-the-ends",
            field(&r, "wrap_end") == "true/h-search"
                && field(&r, "wrap_start") == "true/h-clear"
                && field(&r, "mid_prevented") == "false",
            &r,
        );
        check(
            "history-confirm-buttons-described-by-the-question",
            field(&r, "desc_no") == "Delete all history?"
                && field(&r, "desc_yes") == "Delete all history?"
                && field(&r, "desc_focus") == "true"
                && field(&r, "desc_closed") == "true",
            &r,
        );
    });
}

/// After the history list deleted a row from the focused ×, the focus is on
/// the opener of the row that took its place, not on the page (step 161).
fn history_focus_after_delete_check(app: &App) {
    overlay_eval(
        app,
        "history-delete-keeps-focus-in-the-list",
        "(() => { const a = document.activeElement, li = document.querySelector('#h-list li'); \
          return `first=${!!li && !!a && li.contains(a) && a.hasAttribute('data-open')};el=${a ? a.id || a.tagName : ''}`; })()",
        |r| check("history-delete-keeps-focus-in-the-list", field(&r, "first") == "true", &r),
    );
}

/// The settings page's checked "Appearance" choice.
const APPEARANCE_JS: &str = "(document.querySelector('input[name=s-appearance]:checked') || {value: 'none'}).value";

/// Whether a page is told to be dark.
const PREFERS_DARK_JS: &str = "String(matchMedia('(prefers-color-scheme: dark)').matches)";

/// The preferred colour scheme of the UI's profile and of the content tabs'
/// (0 auto, 1 light, 2 dark).
fn schemes(app: &App) -> (Option<i32>, Option<i32>) {
    (crate::native::color_scheme(&app.win().ui), app.content_view().and_then(crate::native::color_scheme))
}

fn overlay_eval(app: &App, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    eval(app.win().overlay.view(), name, js, then);
}

/// Checks which menu item has the focus (its `data-item`).
fn overlay_active(app: &App, name: &'static str, want: &'static str) {
    overlay_eval(app, name, "document.activeElement.dataset.item || 'none'", move |r| {
        check(name, r == want, format!("{r}, want {want}"));
    });
}

fn settings_eval(app: &App, name: &'static str, js: &str, then: impl Fn(String) + Send + 'static) {
    eval(settings_view(app), name, js, then);
}

/// Clicks the element `selector` names in the settings page (a click the page
/// takes as one, hidden section or not).
fn settings_click(app: &App, selector: &str) {
    settings_js(app, &format!("document.querySelector('{selector}').click()"));
}

fn overlay_click(app: &App, selector: &str) {
    overlay_js(app, &format!("document.querySelector('{selector}').click()"));
}

fn tab_zoom(app: &App) -> u16 {
    app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).map_or(0, |t| t.zoom)
}

/// An address whose host never resolves (`.invalid`): its load fails.
const ERROR_URL: &str = "https://xb-error-page.invalid/yol?q=1";

/// The error page as the tab's document has it. `only_ours`: the body holds
/// nothing but Taser's page; `retry_vis`: the button is on top at its
/// centre; `mark` is set by the test in the document it last saw.
const ERROR_PAGE_JS: &str = "(() => { const g = (id) => document.getElementById(id), h = document.querySelector('h1'), b = g('xb-error-retry'); \
  const r = b ? b.getBoundingClientRect() : null; \
  const hit = r && r.width > 0 ? document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) : null; \
  return [`doc=${document.URL}`, `h1=${h ? h.textContent : ''}`, `url=${g('xb-error-url') ? g('xb-error-url').textContent : ''}`, \
  `retry=${b ? b.textContent : ''}`, `retry_vis=${!!b && hit === b}`, `lang=${document.documentElement.lang}`, \
  `edge=${/edge|microsoft/i.test(document.documentElement.innerText)}`, \
  `only_ours=${!!document.body && document.body.children.length === 1 && document.body.firstElementChild.id === 'xb-error'}`, \
  `title=${document.title}`, `hl=${history.length}`, `mark=${typeof window.__xbErrorMark}`].join(';'); })()";

/// What the policy steps ask to open. Never opened: `record_launch` stands
/// in for the launcher, and the address is not a real one.
const MAIL_URI: &str = "mailto:selftest@example.invalid?subject=taser-selftest";

static LAUNCHED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn record_launch(uri: &str) -> bool {
    LAUNCHED.lock().unwrap().push(uri.to_string());
    true
}

fn launched() -> Vec<String> {
    LAUNCHED.lock().unwrap().clone()
}

/// Runs `handle` for each connection to `listener` on a thread of its own,
/// until the process ends. WebView2 opens spare connections it sends nothing
/// on (the handlers' read timeouts end those): served one at a time, an idle
/// one held up the real request behind it for seconds, and the steps that
/// read what the server saw ran before it saw anything.
fn serve_each(listener: std::net::TcpListener, handle: fn(std::net::TcpStream)) {
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || handle(stream));
        }
    });
}

/// Serves one plain page over http on a free loopback port, until the
/// process ends. Returns the port.
fn serve_http_page() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    serve_each(listener, |mut stream| {
        use std::io::Read;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.read(&mut [0u8; 2048]);
        let body = "<!doctype html><title>Plain</title><body>plain http</body>";
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    Ok(port)
}

/// A host that exists on the internet and that no step needs: step 6 asks for
/// it, and the test hosts' rules (`testhosts`) must stop the request.
const LIVE_HOST_URL: &str = "https://www.iana.org/";

/// The HTTPS-only steps' address: public, plain http, and its https has the
/// wrong certificate (`testhosts` serves one nobody trusts).
const HTTPS_ONLY_HTTP: &str = "http://www.msftconnecttest.com/connecttest.txt?https-only";

/// The HTTPS-only page as the tab's document has it.
const HTTPS_ONLY_JS: &str = "(() => { const g = (id) => document.getElementById(id), h = document.querySelector('h1'); \
  return [`doc=${document.URL}`, `h1=${h ? h.textContent : ''}`, `url=${g('xb-error-url') ? g('xb-error-url').textContent : ''}`, \
  `open=${g('xb-error-open') ? g('xb-error-open').textContent : ''}`, `retry=${g('xb-error-retry') ? g('xb-error-retry').textContent : ''}`].join(';'); })()";

/// What the privacy steps' server was asked: the request target, and
/// whether it came with `Sec-GPC: 1`.
static PRIVACY_HITS: std::sync::Mutex<Vec<(String, bool)>> = std::sync::Mutex::new(Vec::new());

fn privacy_hits() -> Vec<(String, bool)> {
    PRIVACY_HITS.lock().unwrap().clone()
}

/// A loopback page with an image, recording each request's headers.
fn serve_privacy_page() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    serve_each(listener, |mut stream| {
        use std::io::Read;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let head = String::from_utf8_lossy(&buf).to_ascii_lowercase();
        let target = String::from_utf8_lossy(&buf).split(' ').nth(1).unwrap_or("").to_string();
        let gpc = head.lines().any(|l| l.trim() == "sec-gpc: 1");
        PRIVACY_HITS.lock().unwrap().push((target.clone(), gpc));
        let (kind, body) = if target.starts_with("/gpc-img") {
            ("image/svg+xml", "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"/>")
        } else {
            ("text/html", "<!doctype html><title>Privacy</title><body>privacy<img src=\"/gpc-img\"></body>")
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    Ok(port)
}

/// A real (CDP) click in the middle of the active page: a user gesture.
fn click_page(app: &App) {
    if let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) {
        cdp_click(v, 200.0, 200.0);
    }
}

/// The site information panel as the overlay page draws it.
const SITE_JS: &str = "(() => { const g = (id) => document.getElementById(id), geo = document.querySelector('#si-perms input[name=\"si-k-3\"]:checked'); \
  return [`hidden=${g('site').hidden}`, `host=${g('si-host').textContent}`, \
  `names=${[...document.querySelectorAll('#si-perms li > span')].map((e) => e.textContent).join(',')}`, \
  `geo=${geo ? geo.value : ''}`, `focus=${document.activeElement ? document.activeElement.tagName : ''}`, \
  `status=${g('si-status').textContent}`].join(';'); })()";

/// The mark's button that opens the site information panel.
const SITE_BUTTON_JS: &str = "(() => { const b = document.getElementById('site-info'); \
  return [`tag=${b.tagName}`, `in=${b.parentElement.id === 'security'}`, `popup=${b.getAttribute('aria-haspopup')}`, \
  `expanded=${b.getAttribute('aria-expanded')}`].join(';'); })()";

/// The address box's connection mark as drawn, and as told to a screen
/// reader (`name`); `reload`: its button is shown and reachable by Tab.
const SECURITY_JS: &str = "(() => { const g = (id) => document.getElementById(id), m = g('security'), r = m.getBoundingClientRect(), \
  s = g('security-status'), b = g('security-reload'); \
  return [`hidden=${m.hidden}`, `state=${m.dataset.state || ''}`, `tag=${m.tagName}`, `role=${m.getAttribute('role') || ''}`, \
  `text=${m.hidden ? '' : g('security-text').textContent}`, `name=${s.textContent}`, `live=${s.getAttribute('aria-live')}`, \
  `reload=${!m.hidden && !b.hidden && b.tagName === 'BUTTON' && b.tabIndex === 0 && b.getBoundingClientRect().width > 0}`, \
  `w=${r.width}`, `lock=${getComputedStyle(m.querySelector('svg')).display}`, `addr=${g('address').value}`].join(';'); })()";

/// The launch question as the overlay page draws it. `open`: its "Open" button
/// is "hidden", "disabled" (shown as off, `aria-disabled`) or "on";
/// `native`: it is a `disabled` button, which would swallow the presses that
/// restart the wait; `failed`: the failure line is shown.
/// The Web Store question's fields, read back as `key=value;...`.
const STORE_ASK_JS: &str = "(() => { const g = (id) => document.getElementById(id); \
  return [`hidden=${g('ext-ask').hidden}`, `launch=${g('launch').hidden}`, `title=${document.querySelector('#ext-ask h1').textContent}`, \
  `yes=${g('x-yes').hidden ? 'hidden' : g('x-yes').textContent}`, `meta=${g('x-meta').textContent}`, \
  `perms=${g('x-perms').hidden}`, `items=${g('x-perms').children.length}`, \
  `list=${g('x-perms').textContent}`, `note=${g('x-note').textContent}`, `focus=${document.activeElement ? document.activeElement.id : ''}`].join(';'); })()";

const LAUNCH_JS: &str = "(() => { const g = (id) => document.getElementById(id), u = g('l-uri'), o = g('l-open'); \
  return [`hidden=${g('launch').hidden}`, `scheme=${g('l-scheme').textContent}`, `origin=${g('l-origin').textContent}`, \
  `markup=${u.children.length}`, `h=${u.getBoundingClientRect().height}`, \
  `open=${o.hidden ? 'hidden' : o.getAttribute('aria-disabled') === 'true' ? 'disabled' : 'on'}`, `native=${o.disabled}`, \
  `failed=${!g('l-failed').hidden}`, `cancel=${g('l-cancel').textContent}`, \
  `focus=${document.activeElement ? document.activeElement.id : ''}`, `uri=${u.textContent}`].join(';'); })()";

/// A key-down with the live Esc state, as the native hook reads it
/// (`Shortcut::from_key_in` with `esc_exits_fullscreen`).
fn press_live(app: &mut App, key: u32, mods: Mods) -> Option<Shortcut> {
    let sc = Shortcut::from_key_in(key, mods, crate::page_tools::esc_exits_fullscreen(here(app)))?;
    app.handle(UserEvent::Shortcut(here(app), sc));
    Some(sc)
}

/// WebView2's zoom factor of tab `id` (NaN without a view).
fn native_zoom(app: &App, id: TabId) -> f64 {
    app.view(id).and_then(crate::native::zoom_factor).unwrap_or(f64::NAN)
}

/// (DevTools, browser accelerator keys, zoom control) of a webview's settings.
fn settings_of(v: &wry::WebView) -> (bool, bool, bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
    use windows::core::{BOOL, Interface};
    let (mut dev, mut keys, mut zoom) = (BOOL(1), BOOL(0), BOOL(0));
    unsafe {
        if let Ok(s) = v.webview().Settings() {
            let _ = s.AreDevToolsEnabled(&mut dev);
            let _ = s.IsZoomControlEnabled(&mut zoom);
            if let Ok(s3) = s.cast::<ICoreWebView2Settings3>() {
                let _ = s3.AreBrowserAcceleratorKeysEnabled(&mut keys);
            }
        }
    }
    (dev.as_bool(), keys.as_bool(), zoom.as_bool())
}

/// The address bar's zoom indicator: shown, text, inside the address box,
/// topmost at its centre, accessible name.
const ZOOM_UI_JS: &str = "(() => { const b = document.getElementById('zoom'), r = b.getBoundingClientRect(), \
  a = document.getElementById('address-box').getBoundingClientRect(); \
  const hit = r.width > 0 ? document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2) : null; \
  return `hidden=${b.hidden};text=${b.textContent.trim()};w=${r.width};inside=${r.left >= a.left && r.right <= a.right};\
top=${!!hit && b.contains(hit)};label=${b.getAttribute('aria-label')}`; })()";

/// A requestFullscreen button (top left, 300x200) and some text to find.
const FULLSCREEN_HTML: &str = r#"<!doctype html><title>Fullscreen</title>
<style>html,body{margin:0}#go{position:absolute;left:0;top:0;width:300px;height:200px}#stage{margin-top:220px;background:#246;color:#fff}</style>
<button id="go" onclick="document.getElementById('stage').requestFullscreen().then(() => { window.__fs = 'on'; }, (e) => { window.__fs = e.name + ': ' + e.message; })">go</button>
<div id="stage">needle one, needle two, needle three</div>
<script>
// The first of the three pages tries a pop-up as it leaves full screen, and
// says in its title whether it had a gesture and got a window. (Entering used
// up the click's.)
if (location.search === '?fullscreen') document.addEventListener('fullscreenchange', () => {
  if (document.fullscreenElement) return;
  const gesture = navigator.userActivation.isActive ? 'a gesture' : 'no gesture';
  document.title = `Left, ${gesture}, ${window.open('https://example.net/?left') ? 'opened' : 'refused'}`;
});
</script>"#;

/// The fullscreen element and its size against the screen (CSS px).
const FS_PAGE_JS: &str = "(() => { const e = document.fullscreenElement, r = e ? e.getBoundingClientRect() : { width: 0, height: 0 }; \
  return `fs=${e && e.id};ew=${r.width};eh=${r.height};sw=${screen.width};sh=${screen.height};req=${window.__fs}`; })()";

/// The F11 notice text, and the page notice's text after the site name.
const F11_NOTICE: &str = "Full screen — press F11 or Esc to exit";
const PAGE_NOTICE: &str = " is full screen — press Esc to exit";

/// The fullscreen notice as the UI draws it: hidden, its two texts, shown
/// (computed style), covering the UI viewport, topmost at its centre, and the
/// strip under it inert.
const NOTICE_UI_JS: &str = "(() => { const n = document.getElementById('fs-notice'), s = getComputedStyle(n), r = n.getBoundingClientRect(); \
  const hit = document.elementFromPoint(innerWidth / 2, innerHeight / 2); \
  return `hidden=${n.hidden};site=${document.getElementById('fs-notice-site').textContent};\
text=${document.getElementById('fs-notice-text').textContent};\
shown=${s.display !== 'none' && s.visibility === 'visible' && s.opacity === '1'};\
covers=${r.left <= 0 && r.top <= 0 && r.right >= innerWidth && r.bottom >= innerHeight && innerWidth > 0};\
hit=${!!hit && n.contains(hit)};inert=${document.getElementById('strip').inert}`; })()";

/// The notice up over the page, from both sides: the UI webview shown as the
/// notice band, the page under it over the whole window, and the band the
/// topmost of the window's children at its centre (what a click there hits).
fn notice_on_top(app: &App) -> Result<String, String> {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::UI::WindowsAndMessaging::{CWP_SKIPINVISIBLE, ChildWindowFromPointEx};
    let v = app.win().tabs.active().and_then(|id| app.view(id)).ok_or("no active view")?;
    let (w, h) = logical_size(app);
    let want = crate::app::notice_rect(LogicalSize::new(w, h));
    let scale = app.win().window.scale_factor();
    let (wp, ws) = (want.position.to_logical::<f64>(scale), want.size.to_logical::<f64>(scale));
    let (x, y, bw, bh) = bounds_of(app, &app.win().ui);
    let (cx, cy, cw, ch) = bounds_of(app, v);
    let mut host = HWND::default();
    let hit = unsafe {
        let _ = app.win().ui.controller().ParentWindow(&mut host);
        let pt = POINT { x: ((x + bw / 2.0) * scale) as i32, y: ((y + bh / 2.0) * scale) as i32 };
        ChildWindowFromPointEx(HWND(app.win().window.hwnd() as _), pt, CWP_SKIPINVISIBLE)
    };
    let info = format!(
        "notice up {}, ui visible {}, band ({x}, {y}) {bw}x{bh} want ({}, {}) {}x{}, content ({cx}, {cy}) {cw}x{ch} of {w}x{h}, \
         child at band centre {:?}, ui host {:?}",
        app.win().fullscreen.notice_up(),
        visible(&app.win().ui),
        wp.x,
        wp.y,
        ws.width,
        ws.height,
        hit.0,
        host.0
    );
    let ok = app.win().fullscreen.notice_up()
        && visible(&app.win().ui)
        && visible(v)
        && (x - wp.x).abs() <= 1.0
        && (y - wp.y).abs() <= 1.0
        && (bw - ws.width).abs() <= 1.0
        && (bh - ws.height).abs() <= 1.0
        && cx.abs() <= 1.0
        && cy.abs() <= 1.0
        && (cw - w).abs() <= 1.0
        && (ch - h).abs() <= 1.0
        && !host.is_invalid()
        && hit == host;
    if ok { Ok(info) } else { Err(info) }
}

/// The notice checks: `names` = [over the page (native), drawn with `site`
/// and `text` (UI), keyboard focus left with the page].
fn check_notice(app: &App, names: [&'static str; 3], site: &'static str, text: &'static str) {
    check_layout(names[0], notice_on_top(app));
    let name = names[1];
    ui_eval(app, name, NOTICE_UI_JS, move |r| {
        check(
            name,
            field(&r, "hidden") == "false"
                && field(&r, "site") == site
                && field(&r, "text") == text
                && field(&r, "shown") == "true"
                && field(&r, "covers") == "true"
                && field(&r, "hit") == "true"
                && field(&r, "inert") == "true",
            &r,
        );
    });
    let name = names[2];
    quiet_page_eval(app, name, "`focus=${document.hasFocus()}`", move |r| {
        check(name, field(&r, "focus") == "true", &r);
    });
}

/// Replaces the active tab's document (a fresh https://example.com/ page)
/// with `FULLSCREEN_HTML`: a real origin, so the notice has a site to name.
fn write_fullscreen_page(app: &App) {
    let mut lit = String::new();
    crate::tabs::push_json_str(&mut lit, FULLSCREEN_HTML);
    page_js(app, &format!("document.open(); document.write({lit}); document.close();"));
}

/// Keyboard Lock probes, in the top frame and with the method borrowed from
/// a fresh `about:blank` iframe's realm (one no injected script runs in):
/// `window.__kl` / `window.__kl2` become `missing`, `resolved` or
/// `rejected:<name>`.
const KEYBOARD_LOCK_JS: &str = "window.__kl = window.__kl2 = 'pending'; \
  const kl = async (lock) => { if (typeof lock !== 'function') return 'missing'; \
    try { await lock.call(navigator.keyboard, ['Escape', 'F11']); navigator.keyboard.unlock(); return 'resolved'; } \
    catch (e) { return 'rejected:' + e.name; } }; \
  (async () => { const k = navigator.keyboard; window.__kl = await kl(k && k.lock); \
    const f = document.createElement('iframe'); document.body.appendChild(f); \
    const K = f.contentWindow.Keyboard; window.__kl2 = await kl(K && K.prototype.lock); f.remove(); })()";

fn check_layout(name: &str, r: Result<String, String>) {
    match r {
        Ok(info) => {
            log(&format!("INFO {name}: {info}"));
            check(name, true, "");
        }
        Err(detail) => check(name, false, detail),
    }
}

/// Logical (x, y, w, h) of a webview's bounds.
fn bounds_of(app: &App, v: &wry::WebView) -> (f64, f64, f64, f64) {
    let scale = app.win().window.scale_factor();
    let Ok(b) = v.bounds() else { return (f64::NAN, f64::NAN, f64::NAN, f64::NAN) };
    let (p, s) = (b.position.to_logical::<f64>(scale), b.size.to_logical::<f64>(scale));
    (p.x, p.y, s.width, s.height)
}

/// The window fullscreen on its monitor, the strip hidden (the UI webview
/// shown only as the notice band while the notice is up), the active page
/// over the whole window.
fn fullscreen_layout(app: &App) -> Result<String, String> {
    let v = app.win().tabs.active().and_then(|id| app.view(id)).ok_or("no active view")?;
    let m = app.win().window.current_monitor().ok_or("no monitor")?;
    let (ms, mp) = (m.size(), m.position());
    let is = app.win().window.inner_size();
    let ip = app.win().window.inner_position().map_err(|e| e.to_string())?;
    let (w, h) = logical_size(app);
    let (x, y, cw, ch) = bounds_of(app, v);
    let (ux, uy, uw, uh) = bounds_of(app, &app.win().ui);
    let band = crate::app::notice_rect(LogicalSize::new(w, h));
    let scale = app.win().window.scale_factor();
    let (bp, bs) = (band.position.to_logical::<f64>(scale), band.size.to_logical::<f64>(scale));
    let info = format!(
        "fullscreen {:?}, ui visible {} at ({ux}, {uy}) {uw}x{uh}, notice up {}, monitor {ms:?} at {mp:?}, window {is:?} at {ip:?}, \
         content ({x}, {y}) {cw}x{ch} of {w}x{h}",
        app.win().window.fullscreen().is_some(),
        visible(&app.win().ui),
        app.win().fullscreen.notice_up()
    );
    let ui_ok = if app.win().fullscreen.notice_up() {
        visible(&app.win().ui)
            && (ux - bp.x).abs() <= 1.0
            && (uy - bp.y).abs() <= 1.0
            && (uw - bs.width).abs() <= 1.0
            && (uh - bs.height).abs() <= 1.0
    } else {
        !visible(&app.win().ui)
    };
    let ok = app.win().window.fullscreen().is_some()
        && ui_ok
        && visible(v)
        && is.width.abs_diff(ms.width) <= 1
        && is.height.abs_diff(ms.height) <= 1
        && (ip.x - mp.x).abs() <= 1
        && (ip.y - mp.y).abs() <= 1
        && x.abs() <= 1.0
        && y.abs() <= 1.0
        && (cw - w).abs() <= 1.0
        && (ch - h).abs() <= 1.0;
    if ok { Ok(info) } else { Err(info) }
}

/// Not fullscreen, the strip shown, the active page below it; 1200x800
/// unless `maximized`.
fn normal_layout(app: &App, maximized: bool) -> Result<String, String> {
    let v = app.win().tabs.active().and_then(|id| app.view(id)).ok_or("no active view")?;
    let (w, h) = logical_size(app);
    let (x, y, cw, ch) = bounds_of(app, v);
    let ui_h = crate::app::UI_HEIGHT;
    let info = format!(
        "fullscreen {}, maximized {}, ui visible {}, window {w}x{h}, content ({x}, {y}) {cw}x{ch}",
        app.win().window.fullscreen().is_some(),
        app.win().window.is_maximized(),
        visible(&app.win().ui)
    );
    let size_ok = if maximized {
        app.win().window.is_maximized()
    } else {
        !app.win().window.is_maximized() && (w - 1200.0).abs() <= 1.0 && (h - 800.0).abs() <= 1.0
    };
    let ok = app.win().window.fullscreen().is_none()
        && visible(&app.win().ui)
        && visible(v)
        && size_ok
        && x.abs() <= 1.0
        && (y - ui_h).abs() <= 1.0
        && (cw - w).abs() <= 1.0
        && (ch - (h - ui_h)).abs() <= 1.0;
    if ok { Ok(info) } else { Err(info) }
}

thread_local! {
    /// The find session of the find-bar probe.
    static FIND: std::cell::RefCell<Option<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Find>> =
        const { std::cell::RefCell::new(None) };
    /// Browser-process windows before the find bar opened.
    static BASE_WINDOWS: std::cell::RefCell<Vec<isize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// HRESULT `ICoreWebView2Find::Start` completed with (1 = not yet).
static FIND_START: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);

/// Starts WebView2's find (ICoreWebView2_28::Find) for `term` with its own
/// find bar shown: what Ctrl+F does, opened without any key input.
fn find_start(
    v: &wry::WebView,
    term: &str,
) -> windows::core::Result<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Find> {
    use webview2_com::FindStartCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_28, ICoreWebView2Environment15};
    use windows::core::{HSTRING, Interface};
    unsafe {
        let find = v.webview().cast::<ICoreWebView2_28>()?.Find()?;
        let options = v.environment().cast::<ICoreWebView2Environment15>()?.CreateFindOptions()?;
        options.SetFindTerm(&HSTRING::from(term))?;
        options.SetSuppressDefaultFindDialog(false)?;
        find.Start(
            &options,
            &FindStartCompletedHandler::create(Box::new(|hr| {
                FIND_START.store(hr.err().map_or(0, |e| e.code().0), Ordering::Relaxed);
                Ok(())
            })),
        )?;
        Ok(find)
    }
}

/// Visible top-level windows of WebView2's browser process: (HWND, screen
/// rect [left, top, right, bottom]).
fn browser_windows(app: &App) -> Vec<(isize, [i32; 4])> {
    let Some(v) = app.win().tabs.active().and_then(|id| app.view(id)) else { return Vec::new() };
    let mut pid = 0;
    unsafe {
        if v.webview().BrowserProcessId(&mut pid).is_err() {
            return Vec::new();
        }
    }
    windows_of(pid)
}

/// Visible top-level windows of process `pid` (0: none).
fn windows_of(pid: u32) -> Vec<(isize, [i32; 4])> {
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::BOOL;
    struct Ctx {
        pid: u32,
        out: Vec<(isize, [i32; 4])>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the `Ctx` passed to EnumWindows below, alive for the call.
        let ctx = unsafe { &mut *(l.0 as *mut Ctx) };
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        if pid == ctx.pid && unsafe { IsWindowVisible(h) }.as_bool() {
            let mut r = RECT::default();
            let _ = unsafe { GetWindowRect(h, &mut r) };
            ctx.out.push((h.0 as isize, [r.left, r.top, r.right, r.bottom]));
        }
        BOOL(1)
    }
    if pid == 0 {
        return Vec::new();
    }
    let mut ctx = Ctx { pid, out: Vec::new() };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ctx as *mut Ctx as isize));
    }
    ctx.out
}

/// Browser-process windows that were not there before the find started.
fn find_bar(app: &App) -> Vec<(isize, [i32; 4])> {
    let base = BASE_WINDOWS.with(|b| b.borrow().clone());
    browser_windows(app).into_iter().filter(|(h, _)| !base.contains(h)).collect()
}

fn cdp(v: &wry::WebView, method: &str, params: &str) {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::core::HSTRING;
    unsafe {
        let _ = v.webview().CallDevToolsProtocolMethod(
            &HSTRING::from(method),
            &HSTRING::from(params),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(()))),
        );
    }
}

fn cdp_click(v: &wry::WebView, x: f64, y: f64) {
    cdp_click_with(v, x, y, "left", 0);
}

/// A CDP click with `button` ("left", "middle") and CDP `modifiers` (2 = Ctrl).
fn cdp_click_with(v: &wry::WebView, x: f64, y: f64, button: &str, modifiers: u32) {
    for kind in ["mousePressed", "mouseReleased"] {
        let params = format!(
            r#"{{"type":"{kind}","x":{x},"y":{y},"button":"{button}","clickCount":1,"modifiers":{modifiers}}}"#
        );
        cdp(v, "Input.dispatchMouseEvent", &params);
    }
}

/// A left-button drag from (x0, y) to (x1, y) in a few moves.
fn cdp_drag(v: &wry::WebView, x0: f64, x1: f64, y: f64) {
    let ev = |kind: &str, x: f64, buttons: u32| {
        let params =
            format!(r#"{{"type":"{kind}","x":{x},"y":{y},"button":"left","buttons":{buttons},"clickCount":1}}"#);
        cdp(v, "Input.dispatchMouseEvent", &params);
    };
    ev("mousePressed", x0, 1);
    for i in 1..=6 {
        ev("mouseMoved", x0 + (x1 - x0) * f64::from(i) / 6.0, 1);
    }
    ev("mouseReleased", x1, 0);
}

/// The first half of `cdp_drag`: pressed and moved, not released.
fn cdp_drag_hold(v: &wry::WebView, x0: f64, x1: f64, y: f64) {
    let ev = |kind: &str, x: f64| {
        let params = format!(r#"{{"type":"{kind}","x":{x},"y":{y},"button":"left","buttons":1,"clickCount":1}}"#);
        cdp(v, "Input.dispatchMouseEvent", &params);
    };
    ev("mousePressed", x0);
    for i in 1..=6 {
        ev("mouseMoved", x0 + (x1 - x0) * f64::from(i) / 6.0);
    }
}

/// Escape, then the release that ends a `cdp_drag_hold`.
fn cdp_escape_release(v: &wry::WebView, x: f64, y: f64) {
    for kind in ["rawKeyDown", "keyUp"] {
        let params = format!(
            r#"{{"type":"{kind}","key":"Escape","code":"Escape","windowsVirtualKeyCode":27,"nativeVirtualKeyCode":27}}"#
        );
        cdp(v, "Input.dispatchKeyEvent", &params);
    }
    let params = format!(r#"{{"type":"mouseReleased","x":{x},"y":{y},"button":"left","buttons":0,"clickCount":1}}"#);
    cdp(v, "Input.dispatchMouseEvent", &params);
}

fn cdp_wheel(v: &wry::WebView, x: f64, y: f64, dy: f64) {
    let params = format!(r#"{{"type":"mouseWheel","x":{x},"y":{y},"deltaX":0,"deltaY":{dy}}}"#);
    cdp(v, "Input.dispatchMouseEvent", &params);
}

/// WebView2's own mute state for this view (ICoreWebView2_8::IsMuted).
fn is_muted(v: &wry::WebView) -> bool {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows::core::Interface;
    use wry::WebViewExtWindows;
    let Ok(wv) = v.webview().cast::<ICoreWebView2_8>() else { return false };
    let mut muted = windows::core::BOOL(0);
    unsafe { wv.IsMuted(&mut muted).is_ok() && muted.as_bool() }
}

fn tab_url(app: &App, id: TabId) -> String {
    app.win().tabs.get(id).map(|t| t.url.clone()).unwrap_or_default()
}

// ---- Tab search (suite `tab-search`, steps 377-399): the open tabs the
// address bar's suggestions offer ("Switch to tab").

const TS_ZULU: &str = "https://example.net/?tabsrch=zulu";
const TS_ALPHA: &str = "https://duckduckgo.com/?tabsrch=alpha";
const TS_BRAVO: &str = "https://example.org/?tabsrch=bravo";
const TS_DELTA: &str = "https://example.com/?tabsrch=delta";
const TS_ECHO: &str = "https://example.com/?tabsrch=echo";
const TS_CRED: &str = "https://user:pw@httpbin.org/?tabsrch=cred";
const TS_CHARLIE: &str = "https://www.bing.com/?tabsrch=charlie";

/// The pages the tab-search steps open, in strip order, with the title each
/// gets from its test host (example.com, .org and .net say "Example
/// Domain", the other hosts their own name). Every address carries a word
/// no other page has (`tabsrch=...`), so history and bookmarks from earlier
/// suites never match a query that names it. The last page is the active
/// tab; the sixth is the third's page again (two tabs on one page); the
/// seventh has `user:pw@` in its address.
const TAB_SEARCH_PAGES: [(&str, &str); 8] = [
    (TS_ZULU, "Example Domain"),
    (TS_ALPHA, "duckduckgo.com"),
    (TS_BRAVO, "Example Domain"),
    (TS_DELTA, "Example Domain"),
    (TS_ECHO, "Example Domain"),
    (TS_BRAVO, "Example Domain"),
    (TS_CRED, "httpbin.org"),
    (TS_CHARLIE, "www.bing.com"),
];

/// Whether two addresses are one page, whether or not they carry
/// `user:password@` (the strip may keep a tab's address either way).
fn same_page(a: &str, b: &str) -> bool {
    crate::history::without_userinfo(a) == crate::history::without_userinfo(b)
}

/// The first tab, in strip order, on `page`.
fn tab_on(app: &App, page: &str) -> Option<TabId> {
    app.win().tabs.ids().find(|id| app.win().tabs.get(*id).is_some_and(|t| same_page(&t.url, page)))
}

/// The tab-search pages are all open, loaded and titled, in order, and the
/// last one is active.
fn tab_search_ready(app: &App) -> bool {
    let ids: Vec<TabId> = app.win().tabs.ids().collect();
    ids.len() == TAB_SEARCH_PAGES.len()
        && app.win().tabs.active() == ids.last().copied()
        && ids.iter().zip(TAB_SEARCH_PAGES).all(|(id, (page, title))| {
            app.win().tabs.get(*id).is_some_and(|t| !t.loading && t.title == title && same_page(&t.url, page))
        })
}

/// Every tab as `address (title)`, in strip order, `*` before the active one.
fn tab_summary(app: &App) -> String {
    let each = |id: TabId| {
        let t = app.win().tabs.get(id)?;
        let mark = if app.win().tabs.active() == Some(id) { "*" } else { "" };
        Some(format!("{mark}{} ({}){}", t.url, t.title, if t.loading { " loading" } else { "" }))
    };
    app.win().tabs.ids().filter_map(each).collect::<Vec<_>>().join(", ")
}

/// The suggestion list as the overlay draws it, one `tab <address>` (marked
/// "Switch to tab") or `hist <address>` per row, joined by ` | `. The search
/// row, which every list ends with, is not counted.
const SUGGEST_LIST_JS: &str = "(() => { const rows = [...document.querySelectorAll('#suggest li:not([data-search])')].map((li) => \
    ([...li.children].some((c) => c.textContent === 'Switch to tab') ? 'tab ' : 'hist ') \
    + li.querySelector('span:not([role])').textContent); return `list=${rows.join(' | ')}`; })()";

/// The rows of a `SUGGEST_LIST_JS` answer: whether the row is a tab row, and
/// its address.
fn suggest_rows(answer: &str) -> Vec<(bool, &str)> {
    let list = answer.strip_prefix("list=").unwrap_or("");
    list.split(" | ")
        .filter(|row| !row.is_empty())
        .map(|row| match row.strip_prefix("tab ") {
            Some(address) => (true, address),
            None => (false, row.strip_prefix("hist ").unwrap_or(row)),
        })
        .collect()
}

/// Reads the suggestion list and passes `SUGGEST_LIST_JS`'s answer to `then`.
/// A list with no row at all (no search row either: text the address bar
/// refuses) closes the overlay, which then draws nothing, so there is no
/// script to run: the answer is `list=`.
fn read_suggest_list(app: &App, name: &'static str, then: impl Fn(String) + Send + 'static) {
    if app.win().overlay.mode == Mode::Suggest {
        overlay_eval(app, name, SUGGEST_LIST_JS, then);
    } else {
        then("list=".to_string());
    }
}

/// The gate of a step that reads the list: the overlay has drawn one for
/// which `ok` (given its answer) holds.
fn suggest_list_gate(ok: fn(&str) -> bool) -> Gate {
    Gate::script(Script { view: |app| app.win().overlay.view(), js: || SUGGEST_LIST_JS.to_string(), ok })
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

/// Exit code of the second start, or why there is none.
type SecondStart = std::thread::JoinHandle<Result<i32, String>>;

thread_local! {
    static SECOND_START: std::cell::Cell<Option<SecondStart>> = const { std::cell::Cell::new(None) };
}

/// Hard limit for the second start; it is killed and reaped after that.
const SECOND_START_LIMIT: Duration = Duration::from_secs(10);

/// Starts this same executable again against the self-test profile (never
/// the user's), as a second Taser start would be. A watchdog thread
/// waits for it, so the event loop stays free to answer its WM_COPYDATA.
fn spawn_second_start(url: &str) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let err = std::fs::File::create(dir().join("child.err")).map_err(|e| e.to_string())?;
    let mut child = Command::new(exe)
        .arg(url)
        .env("XB_SELFTEST_DIR", dir())
        .env("XB_SELFTEST_CHILD", "1")
        // No dialog if it cannot hand over: it just exits.
        .env("XB_TIMING", dir().join("child-timing.txt"))
        .env("XB_TIMING_QUIT", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(err)
        .spawn()
        .map_err(|e| e.to_string())?;
    let watchdog = std::thread::spawn(move || {
        let end = std::time::Instant::now() + SECOND_START_LIMIT;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status.code().unwrap_or(-1)),
                Ok(None) if std::time::Instant::now() < end => std::thread::sleep(Duration::from_millis(50)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("still running after {SECOND_START_LIMIT:?}: killed"));
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e.to_string());
                }
            }
        }
    });
    SECOND_START.set(Some(watchdog));
    Ok(())
}

/// In the second start (which must only hand over), notes that `what` was
/// reached anyway and says to stop; the scenario checks for such notes.
fn reached_in_child(what: &str) -> bool {
    if std::env::var_os("XB_SELFTEST_CHILD").is_none() {
        return false;
    }
    let _ = std::fs::write(dir().join(format!("child-reached-{what}")), b"");
    true
}

/// Sends WM_COPYDATA to this profile's own IPC window, as a second instance
/// would; the reply is what the receiver returned (1 taken, 0 refused).
fn send_ipc(kind: usize, bytes: &[u8]) -> Option<usize> {
    crate::instance::send_to_self(&crate::store::data_dir()?, kind, bytes)
}

fn order(app: &App) -> Vec<TabId> {
    app.win().tabs.ids().collect()
}

fn ids_csv(ids: &[TabId]) -> String {
    ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(",")
}

/// Direct child windows of the main window (wry's host per webview).
fn host_windows(app: &App) -> usize {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GW_CHILD, GW_HWNDNEXT, GetWindow};
    let mut n = 0;
    let mut next = unsafe { GetWindow(HWND(app.win().window.hwnd() as _), GW_CHILD) };
    while let Ok(child) = next {
        if child.is_invalid() {
            break;
        }
        n += 1;
        next = unsafe { GetWindow(child, GW_HWNDNEXT) };
    }
    n
}

/// Unmuted (silent) audio started by the page's own load-time script.
const AUTOPLAY_HTML: &str = r#"<!doctype html><title>Autoplay</title><script>
window.__ap = 'pending';
const n = 800, b = new ArrayBuffer(44 + n), d = new DataView(b);
const s = (o, t) => { for (let i = 0; i < t.length; i++) d.setUint8(o + i, t.charCodeAt(i)); };
s(0, 'RIFF'); d.setUint32(4, 36 + n, true); s(8, 'WAVE'); s(12, 'fmt ');
d.setUint32(16, 16, true); d.setUint16(20, 1, true); d.setUint16(22, 1, true);
d.setUint32(24, 8000, true); d.setUint32(28, 8000, true); d.setUint16(32, 1, true); d.setUint16(34, 8, true);
s(36, 'data'); d.setUint32(40, n, true);
for (let i = 0; i < n; i++) d.setUint8(44 + i, 128);
const a = new Audio(URL.createObjectURL(new Blob([b], { type: 'audio/wav' })));
a.play().then(() => { window.__ap = 'played'; }, (e) => { window.__ap = e.name; });
</script>"#;

// ---- Several windows (suite `windows`) ----
//
// A second window made by Ctrl+N, its own IPC, fullscreen, the profile's
// state in both strips, a language change, the session with `others` and the
// closing of windows. Every step names the window it works on (`select`):
// a window event or an event for another window may have changed which one
// is current since the step before.

/// The window made last (the second, and later the third).
fn newest_window(app: &App) -> WinId {
    app.wins.ids().last().copied().unwrap_or(WinId::FIRST)
}

fn tab_count(app: &App, id: WinId) -> usize {
    app.wins.get(id).map_or(0, |w| w.tabs.len())
}

fn active_tab_of(app: &App, id: WinId) -> Option<TabId> {
    app.wins.get(id).and_then(|w| w.tabs.active())
}

/// Window `id` has its strip loaded and a tab.
fn window_ready(app: &App, id: WinId) -> bool {
    app.wins.get(id).is_some_and(|w| w.ui_ready && !w.tabs.is_empty())
}

fn fullscreen_of(app: &App, id: WinId) -> bool {
    app.wins.get(id).is_some_and(|w| w.fullscreen.on() && w.window.fullscreen().is_some())
}

/// Window `id`'s strip, to run a script in.
fn strip_of(app: &App, id: WinId) -> Option<&wry::WebView> {
    app.wins.get(id).map(|w| &w.ui)
}

/// Both windows are in `lang`, have loaded their strips again, and the second
/// shows its settings tab (its page loaded again).
fn windows_in(app: &App, lang: crate::i18n::Language) -> bool {
    let second = newest_window(app);
    crate::i18n::current() == lang
        && app.wins.iter().all(|(_, w)| w.ui_ready)
        && app.wins.get(second).is_some_and(|w| {
            let tab = w.tabs.settings_tab();
            tab.is_some() && w.tabs.active() == tab && w.views.iter().any(|(id, v)| Some(*id) == tab && visible(v))
        })
}

fn windows_gate(n: u32) -> Option<Gate> {
    use crate::i18n::Language::{English, Turkish};
    Some(match n {
        // The scripts of the step before are answered: this step ends the
        // view they run in (a language change reloads the strips).
        422 | 427 | 429 | 431 => Gate::app(|_| answered()),
        423 => Gate::app(|app| app.wins.len() == 2 && window_ready(app, newest_window(app))),
        // The second window has its new tab, and the forged command had time to be refused.
        424 => Gate::app(|app| tab_count(app, newest_window(app)) == 2 && answered()),
        425 => Gate::app(|app| fullscreen_of(app, newest_window(app))),
        426 => Gate::app(|app| {
            app.wins.get(newest_window(app)).is_some_and(|w| !w.fullscreen.on() && w.window.fullscreen().is_none())
        }),
        428 => Gate::app(|app| windows_in(app, Turkish)),
        430 => Gate::app(|app| windows_in(app, English)),
        433 => Gate::app(|app| app.wins.len() == 3 && window_ready(app, newest_window(app))),
        435 => Gate::app(|app| app.wins.len() == 3 && app.wins.ids().into_iter().all(|id| window_ready(app, id))),
        436 => Gate::app(|app| {
            app.wins
                .get(newest_window(app))
                .is_some_and(|w| w.overlay.mode == Mode::Menu && w.overlay.view().is_some_and(visible))
        }),
        438 => Gate::app(|app| app.wins.len() == 2 && window_ready(app, newest_window(app))),
        // The second window is on a page (a window of blank tabs is not saved).
        439 => Gate::app(|app| {
            app.wins
                .get(newest_window(app))
                .and_then(|w| w.tabs.active().and_then(|t| w.tabs.get(t)))
                .is_some_and(|t| t.url.starts_with("https://example.com/?window-exit"))
        }),
        // The first window's tab menu is up, and the page's mark is set.
        441 => Gate::app(|app| {
            answered()
                && app
                    .wins
                    .get(WinId::FIRST)
                    .is_some_and(|w| w.overlay.mode == Mode::TabMenu && w.overlay.view().is_some_and(visible))
        }),
        442 => Gate::app(|app| app.wins.len() == 2 && window_ready(app, newest_window(app))),
        // The new window's tab menu is up, and the scripts of step 442 are answered.
        443 | 445 => Gate::app(|app| {
            answered()
                && app
                    .wins
                    .get(newest_window(app))
                    .is_some_and(|w| w.overlay.mode == Mode::TabMenu && w.overlay.view().is_some_and(visible))
        }),
        444 => Gate::app(|app| {
            let tab = recall("win-move-tab") as TabId;
            answered() && app.wins.get(newest_window(app)).and_then(|w| w.tabs.get(tab)).is_some_and(|t| t.muted)
        }),
        446 => Gate::app(|app| fullscreen_of(app, newest_window(app))),
        448 => Gate::app(|app| {
            app.wins
                .get(WinId::FIRST)
                .is_some_and(|w| w.overlay.mode == Mode::Menu && w.overlay.view().is_some_and(visible))
        }),
        _ => return None,
    })
}

/// Reads the profile's session file the way the next start does.
fn read_session_file(app: &App) -> Option<(serde_json::Value, crate::session::Session, serde_json::Value)> {
    let (session_path, window_path) = app.persist.paths()?;
    let read =
        |p: &std::path::Path| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let raw = read(&session_path)?;
    let session = serde_json::from_value(raw.clone()).ok()?;
    Some((raw, session, read(&window_path)?))
}

/// The downloads button: `shown;busy`, as the strip draws it.
const DOWNLOADS_BUTTON_JS: &str = "(() => { const b = document.getElementById('downloads-btn'); \
    return (b.hidden ? 'hidden' : 'shown') + ';' + (b.hasAttribute('data-busy') ? 'busy' : 'idle'); })()";

fn windows_step(app: &mut App, n: u32) {
    use crate::win::Origin;
    // The first window is the one being worked on, unless a step says so.
    app.wins.select(WinId::FIRST);
    let second = newest_window(app);
    match n {
        422 => {
            app.foreground = Some(true);
            crate::overlay::close(app);
            close_extra_tabs(app);
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate("https://example.org/?window-one".into())));
            check("windows-start-with-one-window", app.wins.len() == 1, app.wins.len());
            remember("win-first-tab", active_tab_of(app, WinId::FIRST).map_or(-1, i64::from));
            // Ctrl+N, as the key hook sends it; the loop makes the window after this step.
            check(
                "windows-ctrl-n-asks-for-a-new-window",
                press(app, vk::N, CTRL) == Some(Shortcut::NewWindow),
                "Ctrl+N is not the new window shortcut",
            );
        }
        423 => {
            let first_tab = recall("win-first-tab") as TabId;
            let second_tab = active_tab_of(app, second);
            check(
                "windows-ctrl-n-makes-a-second-window",
                app.wins.len() == 2 && second != WinId::FIRST,
                app.wins.len(),
            );
            check(
                "windows-each-window-has-its-own-tab",
                tab_count(app, WinId::FIRST) == 1
                    && tab_count(app, second) == 1
                    && second_tab.is_some_and(|t| t != first_tab),
                format!("{second_tab:?} and {first_tab}"),
            );
            // Real script in the second strip: a new tab, and a close of the
            // first window's tab, which it must not be able to reach.
            let js = format!("window.ipc.postMessage('new'); window.ipc.postMessage('close:{first_tab}'); 'sent'");
            eval(strip_of(app, second), "windows-second-strip-posts-its-commands", &js, |r| {
                check("windows-second-strip-posts-its-commands", r == "sent", &r);
            });
        }
        424 => {
            let first_tab = recall("win-first-tab") as TabId;
            check(
                "windows-ipc-acts-on-the-window-it-came-from",
                tab_count(app, second) == 2 && tab_count(app, WinId::FIRST) == 1,
                format!("first {}, second {}", tab_count(app, WinId::FIRST), tab_count(app, second)),
            );
            check(
                "windows-a-tab-of-another-window-is-refused",
                app.window_of_tab(first_tab) == Some(WinId::FIRST) && tab_count(app, second) == 2,
                format!("tab {first_tab} is in {:?}", app.window_of_tab(first_tab)),
            );
            // F11 in the second window.
            app.wins.select(second);
            crate::page_tools::on_key(app, PageKey::ToggleFullscreen);
        }
        425 => {
            let (t1, t2) = (active_tab_of(app, WinId::FIRST), active_tab_of(app, second));
            let armed = |o| crate::page_tools::esc_exits_fullscreen(o);
            let (Some(t1), Some(t2)) = (t1, t2) else {
                return check("windows-fullscreen-is-per-window", false, "no tabs");
            };
            check(
                "windows-fullscreen-is-per-window",
                fullscreen_of(app, second)
                    && !fullscreen_of(app, WinId::FIRST)
                    && app.wins.get(WinId::FIRST).is_some_and(|w| !w.fullscreen.on()),
                "the first window is fullscreen too, or the second is not",
            );
            check(
                "windows-esc-is-armed-only-in-the-fullscreen-window",
                armed(Origin::Win(second))
                    && armed(Origin::Tab(t2))
                    && !armed(Origin::Win(WinId::FIRST))
                    && !armed(Origin::Tab(t1)),
                "Esc armed for the wrong window",
            );
            check(
                "windows-esc-stays-the-pages-in-the-other-window",
                Shortcut::from_key_in(pk_escape(), NONE, armed(Origin::Win(WinId::FIRST))).is_none()
                    && Shortcut::from_key_in(pk_escape(), NONE, armed(Origin::Tab(t2)))
                        == Some(Shortcut::Page(PageKey::ExitFullscreen)),
                "Esc maps in the wrong window",
            );
            // Esc in the second window's page while the first is the one worked on.
            app.handle(UserEvent::Shortcut(Origin::Tab(t2), Shortcut::Page(PageKey::ExitFullscreen)));
            check("windows-an-event-selects-the-window-it-is-for", app.win_id() == second, app.win_id());
        }
        426 => {
            let t2 = active_tab_of(app, second);
            check(
                "windows-esc-leaves-fullscreen-in-its-own-window",
                !fullscreen_of(app, second)
                    && !crate::page_tools::esc_exits_fullscreen(Origin::Win(second))
                    && t2.is_some_and(|t| !crate::page_tools::esc_exits_fullscreen(Origin::Tab(t))),
                "still fullscreen or armed",
            );
            // The profile's state reaches every strip: a download counted, a
            // newer Taser on offer. The profile is put back right after the
            // reads are asked for (the strips run them in order).
            let held_downloads = std::mem::take(&mut app.downloads);
            app.handle(UserEvent::Download(crate::downloads::Event::Started {
                op: u64::MAX - 7,
                view: 0,
                uri: "http://127.0.0.1/windows-suite.bin".into(),
                continues: false,
            }));
            let held_latest = app.update.latest.take();
            let held_switch = std::mem::replace(&mut app.settings.value.update_check, true);
            crate::update::page::pretend_newer(app, "99.0.0", "Selftest release notes.");
            eval(strip_of(app, WinId::FIRST), "windows-update-dot-in-the-first-strip", MENU_BUTTON_LABEL_JS, |r| {
                check("windows-update-dot-in-the-first-strip", r == "Menu, update available", &r);
            });
            eval(strip_of(app, second), "windows-update-dot-in-the-second-strip", MENU_BUTTON_LABEL_JS, |r| {
                check("windows-update-dot-in-the-second-strip", r == "Menu, update available", &r);
            });
            eval(
                strip_of(app, WinId::FIRST),
                "windows-downloads-button-in-the-first-strip",
                DOWNLOADS_BUTTON_JS,
                |r| {
                    check("windows-downloads-button-in-the-first-strip", r == "shown;busy", &r);
                },
            );
            eval(strip_of(app, second), "windows-downloads-button-in-the-second-strip", DOWNLOADS_BUTTON_JS, |r| {
                check("windows-downloads-button-in-the-second-strip", r == "shown;busy", &r);
            });
            app.downloads = held_downloads;
            app.update.latest = held_latest;
            app.settings.value.update_check = held_switch;
            crate::update::page::sync_ui(app);
            crate::downloads::sync_ui(app);
            let buttons: Vec<_> = app.wins.iter().map(|(_, w)| w.ext_strip.button()).collect();
            check(
                "windows-every-strip-is-told-about-the-extensions",
                buttons.iter().all(|b| b.is_some() && *b == buttons[0]),
                format!("{buttons:?}"),
            );
        }
        427 => {
            // Settings in the second window reach both.
            app.wins.select(second);
            crate::settings::open(app, None);
            let page = app.win().tabs.settings_tab().unwrap_or_default();
            let before = app.settings.value.appearance;
            let to = if before == crate::settings::Appearance::Dark {
                crate::settings::Appearance::Light
            } else {
                crate::settings::Appearance::Dark
            };
            let themes = |app: &App| app.wins.iter().map(|(_, w)| w.window.theme()).collect::<Vec<_>>();
            app.handle(UserEvent::SettingsPage(page, crate::settings::SettingsCmd::Appearance(to)));
            let want = to.window_theme();
            check(
                "windows-appearance-reaches-every-window",
                themes(app).iter().all(|t| Some(*t) == want),
                format!("{:?}, want {want:?}", themes(app)),
            );
            app.handle(UserEvent::SettingsPage(page, crate::settings::SettingsCmd::Appearance(before)));
            let back = before.window_theme();
            check(
                "windows-appearance-comes-back-in-every-window",
                back.is_none() || themes(app).iter().all(|t| Some(*t) == back),
                format!("{:?}, want {back:?}", themes(app)),
            );
            // And a language: every strip loads again.
            app.handle(UserEvent::SettingsPage(
                page,
                crate::settings::SettingsCmd::Language(crate::settings::LanguageChoice::Turkish),
            ));
        }
        428 => {
            for (name, id) in [
                ("windows-language-reaches-the-first-strip", WinId::FIRST),
                ("windows-language-reaches-the-second-strip", second),
            ] {
                eval(strip_of(app, id), name, &language_strip_js(), move |r| {
                    check(name, field(&r, "lang") == "tr" && field(&r, "tip") == "Yeni sekme (Ctrl+T)", &r);
                });
            }
        }
        429 => {
            let page = app.wins.get(second).and_then(|w| w.tabs.settings_tab()).unwrap_or_default();
            app.handle(UserEvent::SettingsPage(
                page,
                crate::settings::SettingsCmd::Language(crate::settings::LanguageChoice::English),
            ));
        }
        430 => {
            for (name, id) in [
                ("windows-english-is-back-in-the-first-strip", WinId::FIRST),
                ("windows-english-is-back-in-the-second-strip", second),
            ] {
                eval(strip_of(app, id), name, &language_strip_js(), move |r| {
                    check(name, field(&r, "lang") == "en" && field(&r, "tip") == "New tab (Ctrl+T)", &r);
                });
            }
            app.wins.select(second);
            close_settings(app);
            crate::overlay::close(app);
        }
        431 => {
            app.wins.select(second);
            app.handle(UserEvent::Ui(second, UiCommand::Navigate("https://example.com/?window-two".into())));
        }
        432 => {
            // The window focused last is saved first, the other after it.
            app.wins.focus(second);
            // The full run has "clear on exit" on, which keeps the tabs out of the file.
            let held_clear = std::mem::replace(&mut app.settings.value.exit_clear, false);
            crate::session::save(app);
            app.settings.value.exit_clear = held_clear;
            check("windows-store-flushes", crate::store::flush(Duration::from_secs(2)), "writer did not finish in 2 s");
            let Some((raw, session, window)) = read_session_file(app) else {
                return check("windows-session-file-is-read-back", false, "no readable session.json and window.json");
            };
            let first_urls: Vec<&str> = session.tabs.iter().map(|t| t.url.as_str()).collect();
            check("windows-session-keeps-version-1", raw["v"] == 1, &raw);
            check(
                "windows-session-starts-with-the-window-focused-last",
                first_urls == ["https://example.com/?window-two"] && session.window.is_set(),
                format!("{first_urls:?} {:?}", session.window),
            );
            let other = session.others.first();
            check(
                "windows-session-others-hold-the-other-window",
                session.others.len() == 1
                    && other.is_some_and(|o| {
                        o.tabs.len() == 1 && o.tabs[0].url == "https://example.org/?window-one" && o.window.is_set()
                    }),
                format!("{:?}", session.others),
            );
            check(
                "windows-window-json-is-still-written-for-older-versions",
                window["width"] == session.window.width && window["height"] == session.window.height,
                format!("{window} against {:?}", session.window),
            );
            if let Some(o) = other {
                remember("win-saved-width", i64::from(o.window.width));
                app.request_window(crate::app::NewWindow { saved: Some(o.clone()), ..Default::default() });
            }
        }
        433 => {
            let third = newest_window(app);
            // The window made before it: `newest_window` is the third now.
            let second = app.wins.ids().get(1).copied().unwrap_or(WinId::FIRST);
            let saved_width = recall("win-saved-width");
            let url =
                app.wins.get(third).and_then(|w| w.tabs.active().and_then(|t| w.tabs.get(t))).map(|t| t.url.clone());
            check(
                "windows-a-saved-window-comes-back-with-its-tab",
                url.as_deref() == Some("https://example.org/?window-one"),
                format!("{url:?}"),
            );
            // The size asked for, as far as the screen is wide: a window saved
            // wider than the screen opens as wide as the screen.
            let width = app.wins.get(third).map_or(0, |w| i64::from(w.window.inner_size().width));
            let screen = app
                .wins
                .get(third)
                .and_then(|w| w.window.current_monitor())
                .map_or(i64::MAX, |m| i64::from(m.size().width));
            check(
                "windows-a-saved-window-comes-back-at-its-size",
                (width - saved_width.min(screen)).abs() <= 16,
                format!("{width}, saved {saved_width}, screen {screen}"),
            );
            // Closing the third window closes only it; its tab can be reopened.
            app.wins.select(third);
            app.handle(UserEvent::Ui(third, UiCommand::CloseWindow));
            check(
                "windows-closing-a-window-closes-only-it",
                app.wins.len() == 2 && app.wins.get(third).is_none() && !app.quit,
                format!("{} windows, quit {}", app.wins.len(), app.quit),
            );
            check(
                "windows-a-closed-windows-tab-can-be-reopened",
                app.closed.newest() == Some("https://example.org/?window-one"),
                format!("{:?}", app.closed.newest()),
            );
            // The second window's tabs close one by one; the last takes the window.
            for _ in 0..2 {
                app.handle(UserEvent::Shortcut(Origin::Win(second), Shortcut::CloseTab));
            }
            check(
                "windows-closing-the-last-tab-closes-the-window",
                app.wins.len() == 1 && app.wins.get(second).is_none() && !app.quit,
                format!("{} windows, quit {}", app.wins.len(), app.quit),
            );
            // Events for the closed windows and their tabs are dropped.
            let before = tab_count(app, WinId::FIRST);
            app.handle(UserEvent::Ui(second, UiCommand::NewTab));
            app.handle(UserEvent::Shortcut(Origin::Win(third), Shortcut::NewTab));
            app.handle(UserEvent::NoticeTimeout(second, 1));
            app.handle(UserEvent::ProcessFailed {
                origin: Origin::Win(second),
                failure: crate::app::Failure::RendererExited,
            });
            app.handle(UserEvent::Page(u32::MAX, crate::app::PageEvent::Title("gone".into())));
            check(
                "windows-an-event-for-a-closed-window-is-dropped",
                app.wins.len() == 1 && tab_count(app, WinId::FIRST) == before && !app.quit,
                format!("{} windows, {} tabs, quit {}", app.wins.len(), tab_count(app, WinId::FIRST), app.quit),
            );
            // The finale needs two tabs.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
        }
        434 => {
            // Two more windows, to close one that is not the one worked on, and
            // one with its menu open.
            remember("win-first-tabs", tab_count(app, WinId::FIRST) as i64);
            for _ in 0..2 {
                app.request_window(crate::app::NewWindow::default());
            }
        }
        435 => {
            let [_, b, c] = app.wins.ids()[..] else {
                return check("windows-closing-another-window-keeps-the-current-one", false, "not three windows");
            };
            let tabs = recall("win-first-tabs") as usize;
            // The first window is the one worked on; the second is closed.
            app.wins.select(WinId::FIRST);
            app.close_window(b);
            check(
                "windows-closing-another-window-keeps-the-current-one",
                app.wins.len() == 2 && app.wins.get(b).is_none() && app.win_id() == WinId::FIRST,
                format!("{} windows, current {}", app.wins.len(), app.win_id()),
            );
            check(
                "windows-closing-another-window-keeps-the-tabs-of-the-rest",
                tab_count(app, WinId::FIRST) == tabs && tab_count(app, c) == 1,
                format!("first {}, want {tabs}; third {}", tab_count(app, WinId::FIRST), tab_count(app, c)),
            );
            // The menu in the third window, which is closed next.
            app.wins.select(c);
            crate::menu::toggle(app);
        }
        436 => {
            let c = newest_window(app);
            check(
                "windows-the-window-to-close-has-its-menu-open",
                app.wins.get(c).is_some_and(|w| w.overlay.mode == Mode::Menu),
                format!("{:?}", app.wins.get(c).map(|w| w.overlay.mode)),
            );
            app.wins.select(WinId::FIRST);
            let tabs = tab_count(app, WinId::FIRST);
            app.close_window(c);
            check(
                "windows-a-window-closes-with-its-menu-open",
                app.wins.len() == 1 && app.wins.get(c).is_none() && !app.quit && app.win_id() == WinId::FIRST,
                format!("{} windows, quit {}", app.wins.len(), app.quit),
            );
            // The window left still works: it takes a tab and gives it back.
            app.handle(UserEvent::Shortcut(Origin::Win(WinId::FIRST), Shortcut::NewTab));
            let more = tab_count(app, WinId::FIRST) == tabs + 1;
            app.handle(UserEvent::Shortcut(Origin::Win(WinId::FIRST), Shortcut::CloseTab));
            check(
                "windows-the-window-left-still-works",
                more && tab_count(app, WinId::FIRST) == tabs && app.win().overlay.mode == Mode::Hidden,
                format!("{tabs} tabs, then {more}, now {}", tab_count(app, WinId::FIRST)),
            );
        }
        437 => {
            // Exit (Ctrl+Shift+Q, the menu) quits with every window open: a
            // second window for it to keep.
            app.request_window(crate::app::NewWindow::default());
        }
        438 => {
            let second = newest_window(app);
            app.wins.select(second);
            app.handle(UserEvent::Ui(second, UiCommand::Navigate("https://example.com/?window-exit".into())));
        }
        439 => {
            let second = newest_window(app);
            // The tabs a save keeps: pages, not blank tabs.
            let total = app
                .wins
                .iter()
                .flat_map(|(_, w)| {
                    w.tabs.ids().filter_map(|t| w.tabs.get(t)).map(|t| t.url.clone()).collect::<Vec<_>>()
                })
                .filter(|u| u.starts_with("http"))
                .count();
            app.wins.select(second);
            // As the menu page sends it.
            let cmd = UiCommand::parse("menu-pick:exit");
            check(
                "windows-exit-is-a-menu-command",
                cmd == Some(UiCommand::Menu(crate::menu::MenuCmd::Pick(crate::menu::Item::Exit))),
                format!("{cmd:?}"),
            );
            // Without the question about several tabs, which this run would
            // ask (`close-zoom-save` checks it).
            let held_ask = std::mem::replace(&mut app.settings.value.confirm_close, false);
            if let Some(cmd) = cmd {
                app.handle(UserEvent::Ui(second, cmd));
            }
            app.settings.value.confirm_close = held_ask;
            check("windows-exit-asks-to-quit", app.quit, "Exit did not ask for a quit");
            // The quit runs `save_at_exit` once this event is over. The run goes on
            // to its finale, so the same save is made here and read back, with
            // "clear on exit" off for it (the full run has it on).
            app.quit = false;
            let held_clear = std::mem::replace(&mut app.settings.value.exit_clear, false);
            crate::session::save_at_exit(app);
            app.settings.value.exit_clear = held_clear;
            app.persist.rearm_exit_save();
            let read = read_session_file(app);
            let (windows, tabs) = read.as_ref().map_or((0, 0), |(_, s, _)| {
                (1 + s.others.len(), s.tabs.len() + s.others.iter().map(|o| o.tabs.len()).sum::<usize>())
            });
            check(
                "windows-exit-saves-every-window",
                windows == 2 && read.as_ref().is_some_and(|(_, s, _)| s.others.iter().all(|o| o.window.is_set())),
                format!("{windows} windows in the file"),
            );
            check(
                "windows-exit-saves-every-tab",
                tabs == total && tabs > 0,
                format!("{tabs} tabs in the file, {total} open"),
            );
            // Back to one window with its two tabs, for the finale.
            app.close_window(second);
        }
        440 => {
            // "Move to new window" in a tab's context menu. The tab to move is
            // the first one of the first window; its page gets a mark, to see
            // later that the page was not loaded again, and the tab is pinned.
            app.wins.select(WinId::FIRST);
            crate::overlay::close(app);
            let Some(tab) = app.win().tabs.nth(0) else {
                return check("windows-move-has-a-tab-to-move", false, "no tab");
            };
            remember("win-move-tab", i64::from(tab));
            remember("win-move-tabs", tab_count(app, WinId::FIRST) as i64);
            if let Some(cmd) = UiCommand::parse(&format!("pin:{tab}")) {
                app.handle(UserEvent::Ui(WinId::FIRST, cmd));
            }
            eval(
                app.view(tab),
                "windows-a-page-holds-state-before-it-moves",
                "window.__xbMoved = 7; window.__xbMoved",
                |r| check("windows-a-page-holds-state-before-it-moves", r == "7", &r),
            );
            if let Some(cmd) = UiCommand::parse(&format!("tab-menu:{tab}:120")) {
                app.handle(UserEvent::Ui(WinId::FIRST, cmd));
            }
        }
        441 => {
            let tab = recall("win-move-tab") as TabId;
            // What the menu offers: a move, and a mute that says "Mute tab".
            overlay_eval(
                app,
                "windows-the-tab-menu-offers-move-and-mute",
                "(() => { const w = document.getElementById('t-window'), m = document.getElementById('t-mute'); \
                 return [w.hidden, w.textContent, m.hidden, m.textContent].join('|'); })()",
                |r| {
                    check(
                        "windows-the-tab-menu-offers-move-and-mute",
                        r == "false|Move to new window|false|Mute tab",
                        &r,
                    )
                },
            );
            // A tab number of no tab of this window (a forged one) is refused, and the
            // menu stays; the tab's own number moves it.
            if let Some(cmd) = UiCommand::parse("tab-window:4000000") {
                app.handle(UserEvent::Ui(WinId::FIRST, cmd));
            }
            if let Some(cmd) = UiCommand::parse(&format!("tab-window:{tab}")) {
                app.handle(UserEvent::Ui(WinId::FIRST, cmd));
            }
        }
        442 => {
            let tab = recall("win-move-tab") as TabId;
            let before = recall("win-move-tabs") as usize;
            let new = newest_window(app);
            check(
                "windows-a-forged-tab-number-makes-no-window",
                app.wins.len() == 2,
                format!("{} windows", app.wins.len()),
            );
            check(
                "windows-a-moved-tab-keeps-its-id-and-is-alone-in-its-window",
                app.window_of_tab(tab) == Some(new) && tab_count(app, new) == 1,
                format!("tab {tab} is in {:?}; {} tabs there", app.window_of_tab(tab), tab_count(app, new)),
            );
            check(
                "windows-a-pinned-tab-stays-pinned-in-the-new-window",
                app.wins.get(new).and_then(|w| w.tabs.get(tab)).is_some_and(|t| t.pinned()),
                "not pinned",
            );
            check(
                "windows-the-first-window-lost-the-tab-and-has-another-active",
                tab_count(app, WinId::FIRST) + 1 == before
                    && app
                        .wins
                        .get(WinId::FIRST)
                        .is_some_and(|w| w.tabs.get(tab).is_none() && w.tabs.active().is_some()),
                format!("{} tabs, was {before}", tab_count(app, WinId::FIRST)),
            );
            // The page was not loaded again: its mark is still there.
            let view = app.wins.get(new).and_then(|w| w.views.iter().find(|(i, _)| *i == tab).map(|(_, v)| v));
            eval(view, "windows-the-moved-page-was-not-loaded-again", "window.__xbMoved", |r| {
                check("windows-the-moved-page-was-not-loaded-again", r == "7", &r);
            });
            // Its events find the new window.
            app.handle(UserEvent::Page(tab, crate::app::PageEvent::Title("Moved tab".into())));
            check(
                "windows-the-moved-tab-events-reach-the-new-window",
                app.wins.get(new).and_then(|w| w.tabs.get(tab)).is_some_and(|t| t.title == "Moved tab"),
                "the title did not arrive",
            );
            // Its window's only tab does not move.
            check(
                "windows-a-windows-only-tab-is-not-moved",
                !app.move_tab(tab, WinId::FIRST) && app.window_of_tab(tab) == Some(new),
                "the only tab moved",
            );
            // Open the tab menu there: no move item, and "Mute tab" mutes through the menu.
            app.wins.select(new);
            if let Some(cmd) = UiCommand::parse(&format!("tab-menu:{tab}:120")) {
                app.handle(UserEvent::Ui(new, cmd));
            }
        }
        443 => {
            let tab = recall("win-move-tab") as TabId;
            let new = newest_window(app);
            app.wins.select(new);
            overlay_eval(
                app,
                "windows-the-only-tab-has-no-move-item",
                "document.getElementById('t-window').hidden",
                |r| check("windows-the-only-tab-has-no-move-item", r == "true", &r),
            );
            // A real tab of the first window, named from this window's strip, is
            // refused as a forged number is: nothing is asked for or muted, and
            // the menu stays up for its own tab.
            let other = app.wins.get(WinId::FIRST).and_then(|w| w.tabs.nth(0)).unwrap_or(0);
            for text in [format!("tab-window:{other}"), format!("mute:{other}")] {
                if let Some(cmd) = UiCommand::parse(&text) {
                    app.handle(UserEvent::Ui(new, cmd));
                }
            }
            check(
                "windows-a-tab-of-another-window-is-refused-from-this-strip",
                app.win().overlay.mode == Mode::TabMenu
                    && app.take_new_window().is_none()
                    && app.window_of_tab(other) == Some(WinId::FIRST)
                    && app.wins.get(WinId::FIRST).and_then(|w| w.tabs.get(other)).is_some_and(|t| !t.muted),
                "the other window's tab was moved or muted, or the menu closed",
            );
            if let Some(cmd) = UiCommand::parse(&format!("mute:{tab}")) {
                app.handle(UserEvent::Ui(new, cmd));
            }
        }
        444 => {
            let tab = recall("win-move-tab") as TabId;
            let new = newest_window(app);
            check(
                "windows-mute-from-the-tab-menu-mutes-and-closes-it",
                app.wins.get(new).and_then(|w| w.tabs.get(tab)).is_some_and(|t| t.muted)
                    && app.wins.get(new).is_some_and(|w| w.overlay.mode == Mode::Hidden),
                "not muted, or the menu is still up",
            );
            // Its menu again: the item now offers to undo the mute.
            app.wins.select(new);
            if let Some(cmd) = UiCommand::parse(&format!("tab-menu:{tab}:120")) {
                app.handle(UserEvent::Ui(new, cmd));
            }
        }
        445 => {
            let tab = recall("win-move-tab") as TabId;
            let new = newest_window(app);
            app.wins.select(new);
            overlay_eval(
                app,
                "windows-the-menu-of-a-muted-tab-offers-unmute",
                "document.getElementById('t-mute').textContent",
                |r| check("windows-the-menu-of-a-muted-tab-offers-unmute", r == "Unmute tab", &r),
            );
            // The new window's own strip lists the tab it was given.
            ui_eval(
                app,
                "windows-the-new-strip-lists-the-moved-tab",
                &format!("document.querySelectorAll('[data-id=\"{tab}\"]').length"),
                |r| check("windows-the-new-strip-lists-the-moved-tab", r == "1", &r),
            );
            crate::overlay::close(app);
            // F11 in the new window: Esc is its tab's, not the first window's.
            crate::page_tools::on_key(app, PageKey::ToggleFullscreen);
        }
        446 => {
            let tab = recall("win-move-tab") as TabId;
            let new = newest_window(app);
            check(
                "windows-fullscreen-follows-the-moved-tab",
                crate::page_tools::esc_exits_fullscreen(Origin::Tab(tab))
                    && !crate::page_tools::esc_exits_fullscreen(Origin::Win(WinId::FIRST)),
                "Esc is armed for the wrong window",
            );
            app.wins.select(new);
            crate::page_tools::leave_fullscreen(app);
            // Back to one window with two tabs, for the finale.
            app.close_window(new);
            app.wins.select(WinId::FIRST);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        447 => {
            // Esc closing a page that a strip button opened gives the keyboard
            // back to that button: the ⋮ button, as the strip sends it.
            app.wins.select(WinId::FIRST);
            crate::overlay::close(app);
            if let Some(cmd) = UiCommand::parse("menu-toggle") {
                app.handle(UserEvent::Ui(WinId::FIRST, cmd));
            }
        }
        448 => {
            app.wins.select(WinId::FIRST);
            if let Some(cmd) = UiCommand::parse("ov-esc") {
                app.handle(UserEvent::Ui(WinId::FIRST, cmd));
            }
            ui_eval(
                app,
                "windows-esc-returns-the-keyboard-to-the-button-that-opened-the-menu",
                "document.activeElement.id",
                |r| {
                    check("windows-esc-returns-the-keyboard-to-the-button-that-opened-the-menu", r == "menu-btn", &r);
                },
            );
        }
        _ => {}
    }
}

// ---- The downloads page (suite `downloads-list`) ----
//
// Taser's own list of downloads (`downloads`), over the real download
// machinery of suite `downloads`: a slow download from the local server is
// paused, resumed and cancelled from the page's buttons, "Try again" fetches
// it in a tab of its own, and a tab closed under a download leaves it "not
// followed". A small attachment named like a program keeps WebView2's flyout,
// the one place a held file can be decided. A download that has all its
// bytes and no end, which a test cannot make SmartScreen do, is told to the
// model as events with an old clock. Nothing is opened: the shell is asked on
// a thread and the self-test's shell only writes down what it was asked.

/// What the program-named download contains: no program.
const PROGRAM_BODY: &str = "Taser self-test: this is not a program.\n";

/// A made-up webview number for the downloads the steps tell the model of
/// themselves: no tab has it.
const MADE_UP_VIEW: u64 = 9999;

/// A local server on 127.0.0.1 that answers every request with a small
/// attachment named like a program (`holds_flyout`). Returns its port.
fn serve_program() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    serve_each(listener, |mut s| {
        use std::io::Read as _;
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = s.read(&mut [0u8; 2048]);
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
             Content-Disposition: attachment; filename=\"xb-prog.exe\"\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            PROGRAM_BODY.len()
        );
        let _ = s.write_all(head.as_bytes());
        let _ = s.write_all(PROGRAM_BODY.as_bytes());
    });
    Some(port)
}

/// The folder the downloads of this suite go to.
fn dl_folder() -> PathBuf {
    dir().join("dl-list")
}

/// The newest row of the list named `name`.
fn dl_row<'a>(app: &'a App, name: &str) -> Option<&'a crate::downloads::Row> {
    app.downloads.rows().iter().rev().find(|r| r.name == name)
}

/// The rows of the five tabs of step 472, oldest first.
fn dl_five(app: &App) -> Vec<&crate::downloads::Row> {
    app.downloads.rows().iter().filter(|r| r.view > recall("dll-base") as u64).collect()
}

/// The newest row of the list.
fn dl_newest(app: &App) -> Option<&crate::downloads::Row> {
    app.downloads.rows().last()
}

fn dl_newest_state(app: &App) -> Option<crate::downloads::RowState> {
    dl_newest(app).map(|r| r.state)
}

/// The page's rows, newest first: each as its state text, a `|` and its
/// buttons joined by `+`; the rows joined by `;`.
const DL_PAGE_JS: &str = "[...document.querySelectorAll('#d-list > li')].map((li) => \
    li.querySelector('[data-part=state]').textContent + '|' + \
    [...li.querySelectorAll('button')].map((b) => b.dataset.ctl).join('+')).join(';')";

/// Presses `ctl` (a button's `data-ctl`) on the page's newest row.
fn dl_click(app: &App, ctl: &str) {
    overlay_click(app, &format!("#d-list > li:first-child [data-ctl={ctl}]"));
}

/// The first window shows the page, and every script asked of it was answered.
fn downloads_page_up(app: &App) -> bool {
    overlay_shows(app, Mode::Downloads) && answered()
}

/// The newest window shows the page, and every script was answered.
fn second_downloads_page_up(app: &App) -> bool {
    app.wins
        .get(newest_window(app))
        .is_some_and(|w| w.overlay.mode == Mode::Downloads && w.overlay.view().is_some_and(visible))
        && answered()
}

/// The gates of the downloads page's suite.
fn download_list_gate(n: u32) -> Option<Gate> {
    use crate::downloads::{RowState, Why};
    Some(match n {
        // The scripts of the step before are answered: this step navigates the
        // tab they may run in.
        449 => Gate::app(|_| answered()),
        // The slow download began and some of it is in.
        450 => {
            Gate::app(|app| dl_row(app, "xb-slow.bin").is_some_and(|r| r.state == RowState::Running && r.received > 0))
        }
        // The page is up, its rows drawn.
        451 | 459 | 462 | 464 => Gate::app(downloads_page_up),
        452 => Gate::app(|app| answered() && dl_newest_state(app) == Some(RowState::Paused)),
        453 => Gate::app(|app| {
            dl_newest(app).is_some_and(|r| r.state == RowState::Running && r.received > recall("dll-paused"))
        }),
        454 => Gate::app(|app| answered() && dl_newest_state(app) == Some(RowState::Failed(Why::Cancelled))),
        // The retry's tab has begun the same download again, as a row of its own.
        455 => Gate::app(|app| {
            app.downloads.rows().len() == 2
                && dl_newest(app).is_some_and(|r| r.state == RowState::Running && r.received > 0)
        }),
        // The tab closed under it, its webview is parked, and more of the file
        // came in after that (the page it was on was freed, if it is).
        456 => Gate::app(|app| {
            answered()
                && app.downloads.parked() == 1
                && tab_count(app, WinId::FIRST) as i64 == recall("dll-tabs")
                && dl_newest(app).is_some_and(|r| r.state == RowState::Running && r.received > recall("dll-bytes"))
        }),
        // The cancel reached the parked webview's download, and it let go.
        457 => Gate::app(|app| {
            answered() && dl_newest_state(app) == Some(RowState::Failed(Why::Cancelled)) && app.downloads.parked() == 0
        }),
        458 => Gate::app(|app| answered() && app.downloads.rows().is_empty()),
        // The flyout button ran: the page is gone and the flyout is up.
        460 => Gate::app(|app| overlay_closed(app) && flyout_open(app)),
        // The flyout is shut again, and the keyboard is back on the page.
        461 => Gate::app(|app| overlay_closed(app) && !flyout_open(app) && answered()),
        // The tab "Try again" opened fetched the file, and closed after it.
        463 => Gate::app(|app| {
            answered()
                && dl_row(app, "xb-test.txt").is_some_and(|r| r.state == RowState::Done)
                && tab_count(app, WinId::FIRST) as i64 == recall("dll-tabs")
        }),
        // Both asks of the shell were heard (one on each thread).
        465 => Gate::app(|_| crate::native::SHELL_LOG.lock().is_ok_and(|log| log.len() == 2)),
        // The shell could not open what is gone, and the page said so.
        466 => Gate::app(|app| answered() && app.downloads.note.as_ref().is_some_and(|n| n.code == "open-failed")),
        467 => Gate::app(|app| answered() && app.downloads.row(recall("dll-done") as u64).is_none()),
        // The program's download began, and WebView2 opened its flyout for it.
        468 => Gate::app(|app| dl_row(app, "xb-prog.exe").is_some() && flyout_open(app)),
        469 => Gate::app(|app| app.wins.len() == 2 && window_ready(app, newest_window(app))),
        470 => Gate::app(second_downloads_page_up),
        471 => Gate::app(|app| answered() && dl_row(app, "xb-shared.bin").is_none()),
        // The scripts of the step before are answered.
        472 => Gate::app(|_| answered()),
        // All five download in their tabs.
        473 => Gate::app(|app| {
            let five = dl_five(app);
            five.len() == 5 && five.iter().all(|r| r.state == RowState::Running && r.received > 0)
        }),
        // The five tabs closed: four webviews are parked, the oldest was given up.
        474 => Gate::app(|app| app.downloads.parked() == 4 && answered()),
        // The four cancels reached their downloads, and the webviews went.
        475 => Gate::app(|app| {
            app.downloads.parked() == 0
                && dl_five(app).iter().filter(|r| r.state == RowState::Failed(Why::Cancelled)).count() == 4
        }),
        _ => return None,
    })
}

/// A download the steps tell the model of by themselves, `ago` old: its start,
/// and what WebView2 would have said of it.
fn dl_told(app: &mut App, op: u64, uri: String, detail: crate::downloads::Detail, ago: u64) {
    use crate::downloads::Event as Dl;
    let at = std::time::Instant::now().checked_sub(Duration::from_secs(ago)).unwrap_or_else(std::time::Instant::now);
    app.downloads.apply(Dl::Started { op, view: MADE_UP_VIEW, uri, continues: false }, at);
    app.downloads.apply(Dl::Detail { op, detail }, at);
}

fn download_list_step(app: &mut App, n: u32) {
    use crate::downloads::{Detail, Event as Dl, RowState, Why};
    match n {
        449 => {
            app.wins.select(WinId::FIRST);
            crate::overlay::close(app);
            app.foreground = None;
            close_extra_tabs(app);
            // The list is the profile's: the downloads of the suites before are
            // in it, and the steps below count its rows.
            app.downloads.clear_ended(false);
            app.downloads.note = None;
            remember("dll-failed", i64::from(app.downloads.failed));
            let _ = std::fs::create_dir_all(dl_folder());
            if let Some(view) = app.content_view() {
                crate::native::set_download_folder(view, &dl_folder().to_string_lossy());
            }
            let port = serve_attachment();
            remember("dll-port", port.map_or(0, i64::from));
            let slow = serve_slow_attachment();
            check("downloads-list-servers-started", port.is_some() && slow.is_some(), format!("{port:?} {slow:?}"));
            remember("dll-slow", slow.map_or(0, i64::from));
            if let Some(slow) = slow {
                app.handle(UserEvent::Ui(
                    app.win_id(),
                    UiCommand::Navigate(format!("http://127.0.0.1:{slow}/xb-slow.bin")),
                ));
            }
        }
        450 => {
            let row = dl_row(app, "xb-slow.bin");
            check(
                "downloads-list-has-a-row-for-a-running-download",
                row.is_some_and(|r| {
                    r.total == SLOW_DOWNLOAD_LEN as i64
                        && r.path.as_ref().and_then(|p| p.parent()).is_some_and(|d| d.ends_with("dl-list"))
                }),
                format!("{:?}", row.map(|r| (&r.name, r.total, &r.path))),
            );
            // A plain file never meets WebView2's flyout.
            check(
                "downloads-list-a-plain-file-leaves-the-flyout-shut",
                !flyout_open(app) && row.is_some_and(|r| !r.flyout),
                "the flyout is open, or the row says it holds it",
            );
            let sc = press(app, vk::J, CTRL);
            check(
                "downloads-list-ctrl-j-opens-the-page",
                sc == Some(Shortcut::Downloads) && app.win().overlay.mode == Mode::Downloads,
                format!("{sc:?} {:?}", app.win().overlay.mode),
            );
        }
        451 => {
            overlay_eval(app, "downloads-list-draws-a-running-row-with-pause-and-cancel", DL_PAGE_JS, |r| {
                check("downloads-list-draws-a-running-row-with-pause-and-cancel", r == "Downloading|pause+cancel", &r);
            });
            overlay_eval(
                app,
                "downloads-list-is-a-dialog-with-a-status-line-and-the-keyboard-in-it",
                "[document.getElementById('downloads').getAttribute('role'), \
                 document.getElementById('d-list').getAttribute('aria-label'), \
                 document.getElementById('d-status').getAttribute('role'), \
                 document.activeElement.dataset.ctl].join('|')",
                |r| {
                    check(
                        "downloads-list-is-a-dialog-with-a-status-line-and-the-keyboard-in-it",
                        r == "dialog|Downloaded files|status|pause",
                        &r,
                    );
                },
            );
            overlay_eval(
                app,
                "downloads-list-buttons-and-bar-name-their-download",
                "[document.querySelector('[data-ctl=pause]').getAttribute('aria-label'), \
                 document.querySelector('#d-list progress').getAttribute('aria-label')].join('|')",
                |r| {
                    check(
                        "downloads-list-buttons-and-bar-name-their-download",
                        r == "Pause: xb-slow.bin|Download progress: xb-slow.bin",
                        &r,
                    );
                },
            );
            dl_click(app, "pause");
        }
        452 => {
            let d = &app.downloads;
            check(
                "downloads-list-pause-button-pauses-the-download",
                dl_newest_state(app) == Some(RowState::Paused)
                    && d.active == 0
                    && i64::from(d.failed) == recall("dll-failed"),
                format!("{:?} running {} failed {}", dl_newest_state(app), d.active, d.failed),
            );
            overlay_eval(app, "downloads-list-draws-a-paused-row-with-resume-and-cancel", DL_PAGE_JS, |r| {
                check("downloads-list-draws-a-paused-row-with-resume-and-cancel", r == "Paused|resume+cancel", &r);
            });
            overlay_eval(
                app,
                "downloads-list-keyboard-stays-in-the-row-when-its-buttons-change",
                "document.activeElement.dataset.ctl",
                |r| check("downloads-list-keyboard-stays-in-the-row-when-its-buttons-change", r == "resume", &r),
            );
            remember("dll-paused", dl_newest(app).map_or(0, |r| r.received));
            dl_click(app, "resume");
        }
        453 => {
            check(
                "downloads-list-resume-button-resumes-the-download",
                dl_newest_state(app) == Some(RowState::Running) && app.downloads.active == 1,
                format!("{:?} running {}", dl_newest_state(app), app.downloads.active),
            );
            dl_click(app, "cancel");
        }
        454 => {
            check(
                "downloads-list-cancel-button-cancels-the-download",
                dl_newest_state(app) == Some(RowState::Failed(Why::Cancelled)) && app.downloads.note.is_none(),
                format!("{:?} {:?}", dl_newest_state(app), app.downloads.note),
            );
            overlay_eval(app, "downloads-list-draws-a-cancelled-row-with-retry-and-remove", DL_PAGE_JS, |r| {
                check("downloads-list-draws-a-cancelled-row-with-retry-and-remove", r == "Cancelled|retry+remove", &r);
            });
            remember("dll-tabs", tab_count(app, WinId::FIRST) as i64);
            dl_click(app, "retry");
        }
        455 => {
            let tabs = tab_count(app, WinId::FIRST) as i64;
            check(
                "downloads-list-retry-fetches-the-address-in-a-tab-of-its-own",
                tabs == recall("dll-tabs") + 1
                    && app.downloads.rows().len() == 2
                    && app.downloads.rows()[0].state == RowState::Failed(Why::Cancelled),
                format!("{tabs} tabs, was {}; {} rows", recall("dll-tabs"), app.downloads.rows().len()),
            );
            // Its tab closes while the download is on its way: the webview is
            // kept, hidden, so the download goes on and can be controlled.
            remember("dll-bytes", dl_newest(app).map_or(0, |r| r.received));
            if let Some(tab) = app.win().tabs.ids().last() {
                app.close_tab(tab, false);
            }
        }
        456 => {
            let parked = (app.downloads.parked(), app.win().parked.len(), app.win().views.len());
            check(
                "downloads-list-a-closed-tab-keeps-its-download-going-in-a-parked-webview",
                parked == (1, 1, 1)
                    && dl_newest_state(app) == Some(RowState::Running)
                    && dl_newest(app).is_some_and(|r| r.received > recall("dll-bytes")),
                format!("{parked:?} {:?}", dl_newest(app).map(|r| (r.state, r.received))),
            );
            overlay_eval(app, "downloads-list-a-parked-download-still-has-its-buttons", DL_PAGE_JS, |r| {
                check(
                    "downloads-list-a-parked-download-still-has-its-buttons",
                    r.starts_with("Downloading|pause+cancel;"),
                    &r,
                );
            });
            dl_click(app, "cancel");
        }
        457 => {
            check(
                "downloads-list-a-parked-webview-goes-when-its-download-ends",
                app.downloads.parked() == 0 && app.win().parked.is_empty(),
                format!("{} parked, {} in the window", app.downloads.parked(), app.win().parked.len()),
            );
            // The keyboard is on the button that empties the list.
            overlay_js(app, "document.getElementById('d-clear').focus()");
            overlay_click(app, "#d-clear");
        }
        458 => {
            check("downloads-list-clear-takes-every-row-that-is-over", app.downloads.rows().is_empty(), "rows left");
            overlay_eval(
                app,
                "downloads-list-empty-says-so-and-the-keyboard-is-on-the-title",
                "[!document.getElementById('d-empty').hidden, document.getElementById('d-clear').hidden, \
                 document.activeElement.id].join()",
                |r| {
                    check(
                        "downloads-list-empty-says-so-and-the-keyboard-is-on-the-title",
                        r == "true,true,d-title",
                        &r,
                    );
                },
            );
            // Two downloads with all their bytes and no end for longer than a
            // held one waits: a program (WebView2's flyout has the decision) and
            // another type (nothing can, so only "Cancel").
            for (op, name, flyout) in [(9001, "xb-held.exe", true), (9002, "xb-stuck.dat", false)] {
                let detail = Detail {
                    path: Some(dl_folder().join(name)),
                    received: Some(100),
                    total: Some(100),
                    flyout: Some(flyout),
                    ..Detail::default()
                };
                dl_told(app, op, format!("http://127.0.0.1/{name}"), detail, 40);
            }
            crate::downloads::tick(app);
        }
        459 => {
            overlay_eval(
                app,
                "downloads-list-a-held-file-of-another-type-is-stuck-with-cancel-only",
                DL_PAGE_JS,
                |r| {
                    check(
                        "downloads-list-a-held-file-of-another-type-is-stuck-with-cancel-only",
                        r.starts_with("Stuck: the file arrived but did not finish|cancel;"),
                        &r,
                    );
                },
            );
            overlay_eval(app, "downloads-list-a-held-program-points-to-the-download-window", DL_PAGE_JS, |r| {
                check(
                    "downloads-list-a-held-program-points-to-the-download-window",
                    r.ends_with(";Waiting for your decision in the download window|flyout+cancel"),
                    &r,
                );
            });
            overlay_click(app, "[data-ctl=flyout]");
        }
        460 => {
            check(
                "downloads-list-flyout-button-gives-the-page-up-for-the-flyout",
                overlay_closed(app) && flyout_open(app),
                format!("{:?}", app.win().overlay.mode),
            );
            crate::downloads::toggle_flyout(app);
            // The two held rows go with their made-up tab; a failed one takes their
            // place, for "Try again" on an address that works.
            app.downloads.forget_view(MADE_UP_VIEW);
            app.downloads.clear_ended(false);
            let uri = format!("http://127.0.0.1:{}/xb-test.txt", recall("dll-port"));
            let lost = Detail { why: Some(Why::Network), ..Detail::default() };
            dl_told(app, 9200, uri, lost, 0);
            app.downloads.apply(Dl::Finished { op: 9200, ok: false, file: None }, std::time::Instant::now());
            remember("dll-tabs", tab_count(app, WinId::FIRST) as i64);
        }
        // The flyout is shut and has given the keyboard back (a page opened
        // while it does would close on losing it).
        461 => {
            press(app, vk::J, CTRL);
        }
        462 => {
            overlay_eval(app, "downloads-list-draws-a-failed-row-with-its-reason-retry-and-remove", DL_PAGE_JS, |r| {
                check(
                    "downloads-list-draws-a-failed-row-with-its-reason-retry-and-remove",
                    r == "Failed: the connection was lost|retry+remove",
                    &r,
                );
            });
            dl_click(app, "retry");
        }
        463 => {
            let row = dl_row(app, "xb-test.txt");
            let text = row.and_then(|r| r.path.as_ref()).and_then(|p| std::fs::read_to_string(p).ok());
            check(
                "downloads-list-retry-brings-the-file-and-its-tab-closes-after-it",
                text.as_deref() == Some(DOWNLOAD_BODY)
                    && row
                        .and_then(|r| r.path.as_ref())
                        .and_then(|p| p.parent())
                        .is_some_and(|d| d.ends_with("dl-list")),
                format!(
                    "{:?} tabs {} was {}",
                    row.map(|r| (&r.state, &r.path)),
                    tab_count(app, WinId::FIRST),
                    recall("dll-tabs")
                ),
            );
            remember("dll-done", row.map_or(-1, |r| r.id as i64));
        }
        464 => {
            overlay_eval(app, "downloads-list-draws-a-done-row-with-open-folder-and-remove", DL_PAGE_JS, |r| {
                check(
                    "downloads-list-draws-a-done-row-with-open-folder-and-remove",
                    r.starts_with("Done|open+folder+remove;"),
                    &r,
                );
            });
            overlay_eval(
                app,
                "downloads-list-says-a-download-is-done-in-its-status-line",
                "document.getElementById('d-status').textContent",
                |r| {
                    check(
                        "downloads-list-says-a-download-is-done-in-its-status-line",
                        r == "xb-test.txt was downloaded.",
                        &r,
                    )
                },
            );
            // The down arrow goes from a button to the next row.
            overlay_eval(
                app,
                "downloads-list-down-arrow-moves-the-keyboard-to-the-next-row",
                "(() => { const b = document.querySelector('#d-list > li:first-child [data-ctl=open]'); b.focus(); \
                 b.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true, cancelable: true })); \
                 return String(document.activeElement.closest('li') === document.querySelector('#d-list > li:nth-child(2)')); })()",
                |r| check("downloads-list-down-arrow-moves-the-keyboard-to-the-next-row", r == "true", &r),
            );
            if let Ok(mut log) = crate::native::SHELL_LOG.lock() {
                log.clear();
            }
            dl_click(app, "open");
            dl_click(app, "folder");
        }
        465 => {
            let path = app.downloads.row(recall("dll-done") as u64).and_then(|r| r.path.clone());
            let log = crate::native::SHELL_LOG.lock().map(|l| l.clone()).unwrap_or_default();
            // Each ask has a thread of its own: in either order.
            let asked = |folder: bool| log.iter().filter(|(p, f)| Some(p) == path.as_ref() && *f == folder).count();
            check(
                "downloads-list-open-and-show-in-folder-ask-the-shell-for-the-saved-file",
                path.is_some() && asked(false) == 1 && asked(true) == 1,
                format!("{log:?} for {path:?}"),
            );
            // The file goes away: the shell is not asked, and the page says so.
            if let Some(path) = path {
                let _ = std::fs::remove_file(path);
            }
            dl_click(app, "open");
        }
        466 => {
            overlay_eval(
                app,
                "downloads-list-an-open-that-cannot-be-done-is-said-in-the-status-line",
                "document.getElementById('d-status').textContent",
                |r| {
                    check(
                        "downloads-list-an-open-that-cannot-be-done-is-said-in-the-status-line",
                        r == "xb-test.txt could not be opened.",
                        &r,
                    );
                },
            );
            // Delete takes the row that is over off the list.
            overlay_js(
                app,
                "(() => { const b = document.querySelector('#d-list > li:first-child [data-ctl=remove]'); b.focus(); \
                 b.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true, cancelable: true })); })()",
            );
        }
        467 => {
            check(
                "downloads-list-delete-takes-the-row-off-the-list",
                app.downloads.row(recall("dll-done") as u64).is_none(),
                format!("{} rows", app.downloads.rows().len()),
            );
            // A download named like a program keeps WebView2's flyout (step 468),
            // and is in the list too.
            let port = serve_program();
            check("downloads-list-program-server-started", port.is_some(), "no local port");
            if let Some(port) = port {
                app.handle(UserEvent::Ui(
                    app.win_id(),
                    UiCommand::Navigate(format!("http://127.0.0.1:{port}/xb-prog.exe")),
                ));
            }
        }
        468 => {
            let row = dl_row(app, "xb-prog.exe");
            check(
                "downloads-list-a-program-keeps-the-flyout-and-is-in-the-list",
                row.is_some_and(|r| r.flyout) && flyout_open(app),
                format!("{:?}", row.map(|r| (r.state, r.flyout))),
            );
            crate::downloads::toggle_flyout(app);
            // A download that is over, for the other window to remove, and the window.
            let file = dl_folder().join("xb-shared.bin");
            let told = Detail { path: Some(file.clone()), ..Detail::default() };
            dl_told(app, 9300, "http://127.0.0.1/xb-shared.bin".into(), told, 0);
            app.downloads.apply(Dl::Finished { op: 9300, ok: true, file: Some(file) }, std::time::Instant::now());
            app.handle(UserEvent::Shortcut(here(app), Shortcut::NewWindow));
        }
        469 => {
            let new = newest_window(app);
            app.wins.select(new);
            press(app, vk::J, CTRL);
        }
        470 => {
            let new = newest_window(app);
            app.wins.select(new);
            let want = app.downloads.rows().len();
            overlay_eval(
                app,
                "downloads-list-a-second-window-shows-the-same-list",
                "String(document.querySelectorAll('#d-list > li').length)",
                move |r| check("downloads-list-a-second-window-shows-the-same-list", r == want.to_string(), &r),
            );
            overlay_click(app, "#d-list > li[aria-label=\"xb-shared.bin\"] [data-ctl=remove]");
        }
        471 => {
            check(
                "downloads-list-a-row-removed-in-one-window-is-gone-for-the-profile",
                dl_row(app, "xb-shared.bin").is_none(),
                format!("{} rows", app.downloads.rows().len()),
            );
            // Back to the first window with two tabs, for the finale.
            let new = newest_window(app);
            app.close_window(new);
            app.wins.select(WinId::FIRST);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        // More webviews are parked than the cap allows: five downloads, each in
        // a tab of its own, and the five tabs closed.
        472 => {
            app.wins.select(WinId::FIRST);
            crate::overlay::close(app);
            close_extra_tabs(app);
            app.downloads.clear_ended(false);
            // Tab numbers only grow: the five are the ones above this.
            remember("dll-base", app.win().tabs.ids().max().map_or(0, i64::from));
            let port = recall("dll-slow");
            let made: Vec<bool> = (0..5)
                .map(|n| {
                    let url = format!("http://127.0.0.1:{port}/xb-slow.bin?n={n}");
                    app.open_tab(&url, crate::tabs::Placement::End, false).is_ok()
                })
                .collect();
            check("downloads-list-a-tab-opens-for-each-slow-download", made == [true; 5], format!("{made:?}"));
        }
        473 => {
            let five = dl_five(app);
            check(
                "downloads-list-five-slow-downloads-run-at-once",
                five.len() == 5 && five.iter().all(|r| r.state == RowState::Running) && app.downloads.parked() == 0,
                format!("{:?}", five.iter().map(|r| (r.view, r.state)).collect::<Vec<_>>()),
            );
            let tabs: Vec<crate::tabs::TabId> = app.win().tabs.ids().skip(1).collect();
            for tab in tabs {
                app.close_tab(tab, false);
            }
        }
        474 => {
            let five = dl_five(app);
            let states: Vec<RowState> = five.iter().map(|r| r.state).collect();
            // The first tab closed is the oldest parked: its download is the one
            // given up (the oldest tab goes first, whatever order the rows are in).
            let first_closed = five.iter().map(|r| r.view).min();
            let lost: Vec<u64> = five.iter().filter(|r| r.state == RowState::NotFollowed).map(|r| r.view).collect();
            check(
                "downloads-list-past-four-the-oldest-parked-webview-is-given-up",
                states.iter().filter(|s| **s == RowState::Running).count() == 4
                    && lost.len() == 1
                    && lost.first().copied() == first_closed
                    && app.downloads.parked() == 4
                    && app.win().parked.len() == 4
                    && tab_count(app, WinId::FIRST) == 1,
                format!(
                    "{states:?}, lost {lost:?}, {} parked, {} in the window",
                    app.downloads.parked(),
                    app.win().parked.len()
                ),
            );
            // The four that are kept can still be controlled.
            let cancelled: Vec<bool> = five
                .iter()
                .filter(|r| r.state == RowState::Running)
                .map(|r| crate::native::control_operation(r.op, crate::native::DownloadAction::Cancel))
                .collect();
            check(
                "downloads-list-parked-downloads-can-still-be-cancelled",
                cancelled == [true; 4],
                format!("{cancelled:?}"),
            );
        }
        475 => {
            let five = dl_five(app);
            check(
                "downloads-list-parked-webviews-go-with-their-downloads",
                app.downloads.parked() == 0
                    && app.win().parked.is_empty()
                    && five.iter().filter(|r| r.state == RowState::NotFollowed).count() == 1,
                format!(
                    "{} parked, {} in the window, {:?}",
                    app.downloads.parked(),
                    app.win().parked.len(),
                    five.iter().map(|r| r.state).collect::<Vec<_>>()
                ),
            );
            // Two tabs for the finale.
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        _ => {}
    }
}

// ---- The private window (suite `private-window`) ----

/// What the private-window suite's server was asked: each request's target
/// and the `Cookie` header it came with ("" for none).
static PRIVATE_HITS: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

/// The cookies sent with the requests whose target starts with `prefix`.
fn private_hits(prefix: &str) -> Vec<String> {
    let hits = PRIVATE_HITS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    hits.iter().filter(|(target, _)| target.starts_with(prefix)).map(|(_, cookie)| cookie.clone()).collect()
}

/// A local server on 127.0.0.1 for the private-window steps. A request for
/// `/set...` gets the cookie `xbpriv=1` and a page titled "Set"; any other
/// gets a page titled `cookie=` and the cookies it came with (`none` for
/// none), and every request is noted (`private_hits`). Cookies do not follow
/// ports, so the page shows what the browser would send any 127.0.0.1 server.
/// Nothing is fetched from the internet. Returns its port.
fn serve_cookie_page() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    serve_each(listener, |mut s| {
        use std::io::Read as _;
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match s.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        let target = text.split(' ').nth(1).unwrap_or("").to_string();
        if target.is_empty() {
            // One of the spare connections WebView2 opens and sends nothing on.
            return;
        }
        if target.starts_with("/icon.png") {
            // The icon of the pages that link it (`priv-marker`), not recorded.
            let png = icon_png_bytes();
            let _ = write!(
                s,
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png.len()
            );
            let _ = s.write_all(&png);
            return;
        }
        let cookie = text
            .lines()
            .find_map(|l| l.get(..8).filter(|h| h.eq_ignore_ascii_case("cookie: ")).map(|_| l[8..].trim()))
            .unwrap_or("")
            .to_string();
        PRIVATE_HITS.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((target.clone(), cookie.clone()));
        let (extra, title) = if target.starts_with("/set") {
            ("Set-Cookie: xbpriv=1; Path=/; Max-Age=3600\r\n", "Set".to_string())
        } else {
            ("", format!("cookie={}", if cookie.is_empty() { "none" } else { &cookie }))
        };
        // Only the pages the private window alone loads link an icon: a normal
        // window's page on this server would put one in the cache.
        let link = if target.contains("priv-marker") { "<link rel=\"icon\" href=\"/icon.png\">" } else { "" };
        let body = format!("<!doctype html><title>{title}</title>{link}<body>{title}</body>");
        let _ = write!(
            s,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nCache-Control: no-store\r\n{extra}\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    Some(port)
}

/// An address on the suite's server.
fn private_url(path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", recall("priv-port"))
}

/// The private window, if one is open.
fn private_window(app: &App) -> Option<WinId> {
    app.wins.iter().find(|(_, w)| w.private).map(|(id, _)| id)
}

/// The private window has its strip loaded and a tab.
fn private_ready(app: &App) -> bool {
    private_window(app).is_some_and(|id| window_ready(app, id))
}

/// The webview of window `id`'s shown tab.
fn view_in(app: &App, id: WinId) -> Option<&wry::WebView> {
    let w = app.wins.get(id)?;
    let tab = w.tabs.active()?;
    w.views.iter().find(|(t, _)| *t == tab).map(|(_, v)| v)
}

fn private_page_view(app: &App) -> Option<&wry::WebView> {
    private_window(app).and_then(|id| view_in(app, id))
}

/// The overlay page of the private window.
fn private_overlay_view(app: &App) -> Option<&wry::WebView> {
    private_window(app).and_then(|id| app.wins.get(id)).and_then(|w| w.overlay.view())
}

/// Whether the settings page has hidden "Clear browsing data" (a private
/// window has none).
const PRIVATE_CLEAR_ROW_JS: &str = "String(document.getElementById('s-clear').closest('.set-row').hidden)";

/// The settings tab's page of the private window.
fn private_settings_view(app: &App) -> Option<&wry::WebView> {
    let w = private_window(app).and_then(|id| app.wins.get(id))?;
    let tab = w.tabs.settings_tab()?;
    w.views.iter().find(|(id, _)| *id == tab).map(|(_, v)| v)
}

/// The private window shows its settings tab.
fn private_settings_shown(app: &App) -> bool {
    private_window(app).and_then(|id| app.wins.get(id)).is_some_and(|w| {
        let tab = w.tabs.settings_tab();
        tab.is_some() && w.tabs.active() == tab && private_settings_view(app).is_some_and(visible)
    })
}

/// Whether the history list has been drawn.
const PRIVATE_HISTORY_JS: &str = "String(!document.getElementById('history').hidden)";

fn tab_of(app: &App, id: WinId) -> Option<&crate::tabs::Tab> {
    app.wins.get(id).and_then(|w| w.tabs.active().and_then(|t| w.tabs.get(t)))
}

fn title_in(app: &App, id: WinId) -> String {
    tab_of(app, id).map(|t| t.title.clone()).unwrap_or_default()
}

/// Window `id` shows the page of `path` on the suite's server, loaded, with
/// the title the server gave it starting `title`.
fn page_is_in(app: &App, id: WinId, path: &str, title: &str) -> bool {
    tab_of(app, id).is_some_and(|t| t.url.contains(path) && t.title.starts_with(title) && !t.loading)
}

/// Window `id` shows `mode` in its overlay, on screen.
fn overlay_of(app: &App, id: WinId, mode: Mode) -> bool {
    app.wins.get(id).is_some_and(|w| w.overlay.mode == mode && w.overlay.view().is_some_and(visible))
}

/// The strip's "Private" mark: whether it shows, and its text.
const PRIVATE_BADGE_JS: &str = "(() => { const b = document.getElementById('private-badge'); \
    return (b.hidden ? 'hidden' : 'shown') + ';' + b.textContent.trim(); })()";

/// The private new tab page: whether its note shows, what it says, and whether
/// most-visited sites are drawn.
const PRIVATE_NEWTAB_JS: &str = "(() => { const n = document.getElementById('xb-note'), s = document.getElementById('xb-sites'); \
    return (n && !n.hidden ? 'shown' : 'hidden') + ';' + (n ? n.textContent : '') + ';' + (s && !s.hidden ? 'sites' : 'nosites'); })()";

/// The downloads page's status line.
const DL_STATUS_JS: &str = "document.getElementById('d-status').textContent";

/// The rows the downloads page draws.
fn dl_rows(r: &str) -> usize {
    r.split(';').filter(|s| !s.is_empty()).count()
}

fn private_gate(n: u32) -> Option<Gate> {
    use crate::downloads::RowState;
    Some(match n {
        476 => Gate::app(|_| answered()),
        477 => Gate::app(|app| app.wins.len() == 2 && private_ready(app) && answered()),
        // The new tab page has been written into the private window's blank tab.
        478 => Gate::app(|app| private_ready(app) && answered()).and(Script {
            view: private_page_view,
            js: || PRIVATE_NEWTAB_JS.to_string(),
            ok: |r| r.starts_with("shown;"),
        }),
        479 => Gate::app(|app| {
            answered() && private_window(app).is_some_and(|p| page_is_in(app, p, "/set?priv-marker", "Set"))
        }),
        // The private page has its icon too (the page links one).
        480 => Gate::app(|app| {
            page_is_in(app, WinId::FIRST, "/read?first-window", "cookie=")
                && private_window(app).is_some_and(|p| {
                    page_is_in(app, p, "/read?priv-marker", "cookie=")
                        && tab_of(app, p).is_some_and(|t| t.favicon.is_some())
                })
        }),
        481 => Gate::app(|app| {
            private_window(app)
                .is_some_and(|p| tab_count(app, p) == 2 && page_is_in(app, p, "/read?priv-closed", "cookie="))
        }),
        482 => Gate::app(|app| private_window(app).is_some_and(|p| tab_count(app, p) == 1)),
        483 => Gate::app(|app| {
            private_window(app)
                .is_some_and(|p| tab_count(app, p) == 2 && page_is_in(app, p, "/read?priv-opened", "cookie="))
        }),
        484 => Gate::app(|app| private_window(app).is_some_and(|p| overlay_of(app, p, Mode::TabMenu))),
        485 => Gate::app(|app| answered() && private_window(app).is_some_and(|p| overlay_of(app, p, Mode::TabMenu))),
        486 => Gate::app(|app| answered() && private_window(app).is_some_and(|p| overlay_of(app, p, Mode::Menu))),
        487 => Gate::app(|app| answered() && page_is_in(app, WinId::FIRST, "/read?priv-normal", "cookie=")),
        488 => Gate::app(|app| app.downloads.rows().iter().any(|r| r.private && r.state == RowState::Done)),
        489 => Gate::app(|app| answered() && private_window(app).is_some_and(|p| overlay_of(app, p, Mode::Downloads))),
        490 => Gate::app(|app| {
            answered()
                && overlay_of(app, WinId::FIRST, Mode::Downloads)
                && private_window(app).is_some_and(|p| overlay_of(app, p, Mode::Downloads))
        }),
        491 => Gate::app(|app| answered() && app.wins.len() == 2 && private_ready(app)),
        492 => Gate::app(|app| private_window(app).is_some_and(|p| page_is_in(app, p, "/read?priv-again", "cookie="))),
        // The page has drawn the list (a window's first overlay page is shown
        // when it reports ready).
        493 => Gate::app(|app| answered() && private_window(app).is_some_and(|p| overlay_of(app, p, Mode::History)))
            .and(Script { view: private_overlay_view, js: || PRIVATE_HISTORY_JS.to_string(), ok: |r| r == "true" }),
        // The settings page is a tab of the window, drawn: it has hidden
        // the row (the page draws that when it gets the settings).
        494 => Gate::app(|app| answered() && private_settings_shown(app)).and(Script {
            view: private_settings_view,
            js: || PRIVATE_CLEAR_ROW_JS.to_string(),
            ok: |r| r == "true",
        }),
        495 => Gate::app(|_| answered()),
        _ => return None,
    })
}

fn private_window_step(app: &mut App, n: u32) {
    // The first window is the one being worked on, unless a step says so.
    app.wins.select(WinId::FIRST);
    let p = private_window(app);
    let now = std::time::Instant::now();
    match n {
        476 => {
            app.foreground = Some(true);
            crate::overlay::close(app);
            // Two tabs in the first window: the finale needs them, and a tab
            // that is not its window's only one is what a move would take.
            if tab_count(app, WinId::FIRST) < 2 {
                app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
            }
            let port = serve_cookie_page();
            check("private-test-server-started", port.is_some(), format!("{port:?}"));
            remember("priv-port", port.map_or(0, i64::from));
            // A page in the first window, which the session file must keep (a window
            // of blank tabs is not saved, and the suites before leave only blank ones).
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(private_url("/read?first-window"))));
            check(
                "private-ctrl-shift-n-asks-for-a-private-window",
                press(app, vk::N, CTRL_SHIFT) == Some(Shortcut::PrivateWindow),
                "Ctrl+Shift+N is not the private window shortcut",
            );
        }
        477 => {
            let want = crate::settings::download_dir_in_effect(app);
            let w = p.and_then(|id| app.wins.get(id));
            check(
                "private-ctrl-shift-n-makes-a-private-window",
                app.wins.len() == 2 && w.is_some() && app.wins.get(WinId::FIRST).is_some_and(|w| !w.private),
                format!("{} windows, private {:?}", app.wins.len(), p),
            );
            check(
                "private-window-caption-says-private",
                w.is_some_and(|w| w.window.title() == "Taser (private)" && w.title == "Taser (private)"),
                format!("{:?}", w.map(|w| w.window.title())),
            );
            let private_view = p.and_then(|id| view_in(app, id));
            let first_view = view_in(app, WinId::FIRST);
            check(
                "private-webview-is-in-the-private-profile",
                private_view.is_some_and(|v| {
                    crate::native::is_private(v) && crate::native::profile_name(v).as_deref() == Some("XbPrivate")
                }),
                format!("{:?}", private_view.map(crate::native::profile_name)),
            );
            check(
                "private-the-first-windows-webview-is-not-private",
                first_view.is_some_and(|v| {
                    !crate::native::is_private(v) && crate::native::profile_name(v).as_deref() != Some("XbPrivate")
                }),
                format!("{:?}", first_view.map(crate::native::profile_name)),
            );
            let norm = |s: String| s.replace('/', "\\").trim_end_matches('\\').to_lowercase();
            let folder = private_view.and_then(crate::native::download_folder);
            check(
                "private-profile-saves-downloads-where-the-setting-says",
                want.is_some() && folder.clone().map(norm) == want.clone().map(norm),
                format!("{folder:?} against {want:?}"),
            );
            let level = app.settings.value.tracking.level();
            let tracking = private_view.and_then(crate::native::tracking);
            check(
                "private-profile-has-the-tracking-level-of-the-setting",
                tracking == Some(level),
                format!("{tracking:?} against {level}"),
            );
            check(
                "private-autofill-and-password-saving-are-off",
                private_view.and_then(crate::native::content_settings) == Some((false, false)),
                format!("{:?}", private_view.and_then(crate::native::content_settings)),
            );
            eval(p.and_then(|id| strip_of(app, id)), "private-strip-shows-the-private-mark", PRIVATE_BADGE_JS, |r| {
                check("private-strip-shows-the-private-mark", r == "shown;Private", &r);
            });
            eval(strip_of(app, WinId::FIRST), "private-a-normal-strip-has-no-private-mark", PRIVATE_BADGE_JS, |r| {
                check("private-a-normal-strip-has-no-private-mark", r == "hidden;Private", &r);
            });
        }
        478 => {
            let Some(p) = p else { return check("private-new-tab-page-says-what-is-kept", false, "no private window") };
            eval(view_in(app, p), "private-new-tab-page-says-what-is-kept", PRIVATE_NEWTAB_JS, |r| {
                check(
                    "private-new-tab-page-says-what-is-kept",
                    r.starts_with("shown;") && r.contains("not added to your history") && r.ends_with(";nosites"),
                    &r,
                );
            });
            app.handle(UserEvent::Ui(p, UiCommand::Navigate(private_url("/set?priv-marker"))));
        }
        479 => {
            let Some(p) = p else { return };
            app.handle(UserEvent::Ui(p, UiCommand::Navigate(private_url("/read?priv-marker"))));
        }
        480 => {
            let Some(p) = p else { return };
            let cookies = private_hits("/read?priv-marker");
            check(
                "private-a-cookie-set-in-a-private-window-is-sent-back",
                title_in(app, p) == "cookie=xbpriv=1" && cookies.iter().any(|c| c.contains("xbpriv=1")),
                format!("{:?}, the server saw {cookies:?}", title_in(app, p)),
            );
            // The private tab has its icon (the strip draws it), and no site
            // icon is kept for the new tab page.
            let site = format!("127.0.0.1:{}", recall("priv-port"));
            let tab_icon = tab_of(app, p).is_some_and(|t| t.favicon.is_some());
            check(
                "private-tab-icon-is-not-kept-for-the-new-tab-page",
                tab_icon && app.icons.get(&site).is_none(),
                format!("tab icon {tab_icon}, {} icon(s) kept", app.icons.len()),
            );
            check(
                "private-pages-leave-no-history",
                app.history.list("priv-marker").1 == 0,
                format!("{} entries", app.history.list("priv-marker").1),
            );
            // The first window's place is known, and the file is written as it
            // would be (the windows suite does the same).
            crate::session::track_window(app);
            let held_clear = std::mem::replace(&mut app.settings.value.exit_clear, false);
            crate::session::save(app);
            app.settings.value.exit_clear = held_clear;
            let flushed = crate::store::flush(Duration::from_secs(2));
            let read = read_session_file(app);
            let first = app.wins.get(WinId::FIRST).map(|w| w.placement).unwrap_or_default();
            check(
                "private-tabs-are-not-in-the-session-file",
                read.as_ref().is_some_and(|(raw, _, _)| !raw.to_string().contains("priv-")),
                format!("{:?}", read.as_ref().map(|(raw, _, _)| raw.to_string())),
            );
            check(
                "private-window-is-not-in-the-session-file",
                read.as_ref().is_some_and(|(_, s, _)| s.others.is_empty() && s.window == first),
                format!("{:?}", read.as_ref().map(|(_, s, _)| (&s.others, s.window))),
            );
            check(
                "private-the-normal-window-is-saved-as-before",
                flushed
                    && read
                        .as_ref()
                        .is_some_and(|(_, s, _)| s.tabs.iter().any(|t| t.url.contains("/read?first-window"))),
                format!(
                    "flushed {flushed}, {:?}",
                    read.as_ref().map(|(_, s, _)| s.tabs.iter().map(|t| &t.url).collect::<Vec<_>>())
                ),
            );
            check(
                "private-window-json-has-the-normal-windows-place",
                read.as_ref()
                    .is_some_and(|(_, _, w)| w["x"] == first.x && w["y"] == first.y && w["width"] == first.width),
                format!("{:?} against {first:?}", read.as_ref().map(|(_, _, w)| w.to_string())),
            );
            // A second private tab, to close and to open from.
            app.handle(UserEvent::Shortcut(Origin::Win(p), Shortcut::NewTab));
            app.handle(UserEvent::Ui(p, UiCommand::Navigate(private_url("/read?priv-closed"))));
        }
        481 => {
            let Some(p) = p else { return };
            remember("priv-closed", app.closed.len() as i64);
            app.handle(UserEvent::Shortcut(Origin::Win(p), Shortcut::CloseTab));
        }
        482 => {
            let Some(p) = p else { return };
            check(
                "private-closing-a-private-tab-is-not-remembered",
                app.closed.len() as i64 == recall("priv-closed")
                    && !app.closed.newest().is_some_and(|u| u.contains("priv-")),
                format!("{} remembered, newest {:?}", app.closed.len(), app.closed.newest()),
            );
            // Ctrl+Shift+T is the normal windows': here it does nothing (a page the
            // others closed is not reopened in private).
            app.wins.select(p);
            let (here_tabs, first_tabs, stack) = (tab_count(app, p), tab_count(app, WinId::FIRST), app.closed.len());
            app.closed.push("https://example.com/closed-in-a-normal-window", 0);
            press(app, vk::T, CTRL_SHIFT);
            let (here_after, first_after, stack_after) =
                (tab_count(app, p), tab_count(app, WinId::FIRST), app.closed.len());
            app.closed.pop();
            check(
                "private-ctrl-shift-t-does-nothing-in-a-private-window",
                here_after == here_tabs && first_after == first_tabs && stack_after == stack + 1,
                format!(
                    "{here_tabs}->{here_after} tabs, {first_tabs}->{first_after} in the first, stack {stack}->{stack_after}"
                ),
            );
            app.wins.select(WinId::FIRST);
            remember("priv-first-tabs", tab_count(app, WinId::FIRST) as i64);
            // What a page's window.open and a Ctrl+click raise.
            if let Some(opener) = app.wins.get(p).and_then(|w| w.tabs.active()) {
                app.handle(UserEvent::OpenTab {
                    opener,
                    url: private_url("/read?priv-opened"),
                    background: false,
                    window: None,
                });
            }
        }
        483 => {
            let Some(p) = p else { return };
            let opened = app.wins.get(p).and_then(|w| w.tabs.active());
            check(
                "private-a-page-opened-from-a-private-tab-is-a-private-tab",
                tab_count(app, p) == 2
                    && tab_count(app, WinId::FIRST) as i64 == recall("priv-first-tabs")
                    && opened.is_some_and(|t| app.window_of_tab(t) == Some(p))
                    && view_in(app, p).is_some_and(crate::native::is_private),
                format!("{} tabs in it, {} in the first", tab_count(app, p), tab_count(app, WinId::FIRST)),
            );
            let moved = opened.is_some_and(|t| app.move_tab(t, WinId::FIRST));
            check(
                "private-a-private-tab-does-not-move-to-a-normal-window",
                !moved && opened.is_some_and(|t| app.window_of_tab(t) == Some(p)) && tab_count(app, p) == 2,
                format!("moved {moved}"),
            );
            let normal = app.wins.get(WinId::FIRST).and_then(|w| w.tabs.active());
            let moved = normal.is_some_and(|t| app.move_tab(t, p));
            check(
                "private-a-normal-tab-does-not-move-to-a-private-window",
                !moved
                    && normal.is_some_and(|t| app.window_of_tab(t) == Some(WinId::FIRST))
                    && tab_count(app, p) == 2
                    && view_in(app, WinId::FIRST).is_some_and(|v| !crate::native::is_private(v)),
                format!("moved {moved}"),
            );
            // The tab menu of a private tab.
            if let Some(t) = opened {
                app.wins.select(p);
                crate::strip::on_command(app, crate::strip::StripCmd::Menu { id: t, x: 100 });
            }
        }
        484 => {
            app.wins.select(p.unwrap_or(WinId::FIRST));
            overlay_eval(
                app,
                "private-the-tab-menu-has-no-move-to-new-window",
                "document.getElementById('t-window').hidden",
                |r| {
                    check("private-the-tab-menu-has-no-move-to-new-window", r == "true", &r);
                },
            );
        }
        485 => {
            let Some(p) = p else { return };
            app.wins.select(p);
            // A forged "move to new window" from the menu that is open.
            if let Some(t) = app.win().tabs.active() {
                app.handle(UserEvent::Ui(p, UiCommand::Strip(crate::strip::StripCmd::MoveToWindow(t))));
            }
            crate::overlay::close(app);
            app.handle(UserEvent::Ui(p, UiCommand::Ext(crate::ext_ui::ExtCmd::Actions(100))));
            let hidden = app.win().overlay.mode == Mode::Hidden;
            check("private-the-extensions-button-is-refused", hidden, format!("{:?}", app.win().overlay.mode));
            app.handle(UserEvent::Ui(p, UiCommand::Menu(crate::menu::MenuCmd::Pick(crate::menu::Item::Extensions))));
            check(
                "private-the-extensions-page-is-refused",
                app.win().overlay.mode == Mode::Hidden,
                format!("{:?}", app.win().overlay.mode),
            );
            crate::popup::open(app, "abcdefghijklmnopabcdefghijklmnop", "popup.html", 100.0);
            check(
                "private-an-extension-popup-is-refused",
                crate::popup::extension(app).is_none() && crate::popup::view(app).is_none(),
                format!("{:?}", crate::popup::extension(app)),
            );
            // A forged "Clear browsing data" (the normal profile's): not obeyed.
            let entries = app.history.list("").1;
            app.win_mut().overlay.mode = Mode::History;
            app.handle(UserEvent::Ui(p, UiCommand::Overlay(crate::overlay::OverlayCmd::ClearData)));
            crate::overlay::close(app);
            check(
                "private-a-forged-clear-browsing-data-is-refused",
                entries > 0 && app.history.list("").1 == entries,
                format!("{entries} entries before, {} after", app.history.list("").1),
            );
            // The profile has the browser's own extensions and none of Taser's.
            let name = "private-profile-has-none-of-the-extensions";
            if let Some(view) = view_in(app, p) {
                eval_started(name);
                crate::native::list_extensions(view, move |r| {
                    let ids = r.map(|all| all.into_iter().map(|e| e.id).collect::<Vec<_>>());
                    let own =
                        ids.as_ref().map(|ids| ids.iter().filter(|id| !crate::extensions::is_builtin(id)).count());
                    check(name, own == Ok(0), format!("{ids:?}"));
                    eval_answered(name);
                });
            } else {
                check(name, false, "no private webview");
            }
            remember("priv-first-tabs", tab_count(app, WinId::FIRST) as i64);
            // An address another program hands over goes to a normal window.
            app.handle(UserEvent::OpenFromOtherInstance(Some(private_url("/read?priv-handover"))));
            app.wins.select(p);
            crate::menu::toggle(app);
        }
        486 => {
            let Some(p) = p else { return };
            check("private-a-forged-move-to-new-window-makes-no-window", app.wins.len() == 2, app.wins.len());
            check(
                "private-an-address-from-another-program-opens-in-a-normal-window",
                tab_count(app, WinId::FIRST) as i64 == recall("priv-first-tabs") + 1 && tab_count(app, p) == 2,
                format!("{} tabs in the first, {} in the private", tab_count(app, WinId::FIRST), tab_count(app, p)),
            );
            app.wins.select(p);
            overlay_eval(
                app,
                "private-menu-has-no-extensions-row-and-offers-a-private-window",
                "document.getElementById('m-extensions').hidden + ';' + \
                 !!document.querySelector('[data-item=new-private-window]')",
                |r| {
                    check("private-menu-has-no-extensions-row-and-offers-a-private-window", r == "true;true", &r);
                },
            );
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(private_url("/read?priv-normal"))));
        }
        487 => {
            let Some(p) = p else { return };
            let cookies = private_hits("/read?priv-normal");
            check(
                "private-a-private-cookie-is-not-sent-from-a-normal-window",
                !title_in(app, WinId::FIRST).contains("xbpriv")
                    && !cookies.is_empty()
                    && cookies.iter().all(|c| !c.contains("xbpriv")),
                format!("{:?}, the server saw {cookies:?}", title_in(app, WinId::FIRST)),
            );
            check(
                "private-normal-visits-are-still-recorded-in-the-history",
                app.history.list("priv-normal").1 >= 1,
                format!("{} entries", app.history.list("priv-normal").1),
            );
            app.wins.select(p);
            crate::overlay::close(app);
            app.wins.select(WinId::FIRST);
            // A download from a private tab, into the suite's folder.
            let _ = std::fs::create_dir_all(dl_folder());
            if let Some(view) = view_in(app, p) {
                crate::native::set_download_folder(view, &dl_folder().to_string_lossy());
            }
            remember("priv-dl-normal", app.downloads.views(now, false).len() as i64);
            remember("priv-dl-started", i64::from(app.downloads.started_in(false)));
            let port = serve_attachment();
            let url = format!("http://127.0.0.1:{}/", port.unwrap_or(0));
            app.handle(UserEvent::Ui(p, UiCommand::Navigate(url)));
        }
        488 => {
            let Some(p) = p else { return };
            check(
                "private-download-is-in-the-private-list-only",
                app.downloads.views(now, true).len() == 1
                    && app.downloads.views(now, false).len() as i64 == recall("priv-dl-normal"),
                format!(
                    "{} private rows, {} normal",
                    app.downloads.views(now, true).len(),
                    app.downloads.views(now, false).len()
                ),
            );
            check(
                "private-download-is-counted-for-private-windows-only",
                app.downloads.started_in(true) == 1
                    && i64::from(app.downloads.started_in(false)) == recall("priv-dl-started"),
                format!("{} private, {} normal", app.downloads.started_in(true), app.downloads.started_in(false)),
            );
            // Its status line ("downloaded") is for private windows only.
            check(
                "private-the-status-line-of-a-private-download-is-private",
                app.downloads.note.as_ref().is_some_and(|n| n.private && n.code == "done"),
                format!("{:?}", app.downloads.note),
            );
            app.wins.select(p);
            crate::downloads::open(app);
        }
        489 => {
            let Some(p) = p else { return };
            app.wins.select(p);
            overlay_eval(app, "private-downloads-page-lists-the-private-download", DL_PAGE_JS, |r| {
                check("private-downloads-page-lists-the-private-download", dl_rows(&r) == 1, &r);
            });
            app.wins.select(WinId::FIRST);
            // The private window's page took the private line when it opened (a
            // page shows what it was told and forgets it): tell it again, as
            // when a private download ends, and open the normal page.
            app.downloads.note =
                Some(crate::downloads::Said { code: "done", name: "xb-test.txt".to_string(), private: true });
            crate::downloads::open(app);
        }
        490 => {
            let Some(p) = p else { return };
            // Opening the normal page leaves the private line alone, and does not draw it.
            check(
                "private-opening-a-normal-downloads-page-keeps-the-private-status-line",
                app.downloads.note.as_ref().is_some_and(|n| n.private),
                format!("{:?}", app.downloads.note),
            );
            overlay_eval(app, "private-a-normal-downloads-page-does-not-tell-of-it", DL_STATUS_JS, |r| {
                check("private-a-normal-downloads-page-does-not-tell-of-it", !r.contains("xb-test"), &r);
            });
            overlay_eval(app, "private-a-normal-downloads-page-does-not-list-it", DL_PAGE_JS, |r| {
                check(
                    "private-a-normal-downloads-page-does-not-list-it",
                    dl_rows(&r) as i64 == recall("priv-dl-normal"),
                    &r,
                );
            });
            // The last private window closes: its downloads leave the list, and
            // no private webview is left.
            app.close_window(p);
            check(
                "private-closing-the-last-private-window-ends-its-downloads",
                app.downloads.views(now, true).is_empty()
                    && app.downloads.started_in(true) == 0
                    && app.private_view().is_none()
                    && app.downloads.views(now, false).len() as i64 == recall("priv-dl-normal")
                    && app.downloads.rows().iter().all(|r| !r.state.live() || !r.private)
                    && app.downloads.note.is_none(),
                format!("{} private rows", app.downloads.views(now, true).len()),
            );
            check(
                "private-closing-the-private-window-leaves-the-normal-one",
                app.wins.len() == 1 && !app.quit && private_window(app).is_none(),
                format!("{} windows, quit {}", app.wins.len(), app.quit),
            );
            // Another private window, in the profile that has just lost its last webview.
            press(app, vk::N, CTRL_SHIFT);
        }
        491 => {
            let Some(p) = p else { return };
            crate::overlay::close(app);
            app.handle(UserEvent::Ui(p, UiCommand::Navigate(private_url("/read?priv-again"))));
        }
        492 => {
            let Some(p) = p else { return };
            let cookies = private_hits("/read?priv-again");
            check(
                "private-a-new-private-window-starts-without-the-old-cookies",
                !title_in(app, p).contains("xbpriv")
                    && !cookies.is_empty()
                    && cookies.iter().all(|c| !c.contains("xbpriv")),
                format!("{:?}, the server saw {cookies:?}", title_in(app, p)),
            );
            // The history page of this window, to see what it offers. Only
            // once the page has loaded: a page that starts loading closes the
            // overlay (`PageEvent::Loading`), so asked for with the navigation
            // it would never be drawn.
            app.wins.select(p);
            crate::overlay::toggle_history(app);
        }
        493 => {
            let Some(p) = p else { return };
            app.wins.select(p);
            // The list is drawn (the button shows by default) and has no button.
            overlay_eval(
                app,
                "private-the-history-page-has-no-clear-browsing-data",
                &format!("{PRIVATE_HISTORY_JS} + ';' + document.getElementById('h-clear').hidden"),
                |r| {
                    check("private-the-history-page-has-no-clear-browsing-data", r == "true;true", &r);
                },
            );
            // The settings page next: a tab of this window.
            crate::settings::open(app, Some(crate::settings::Section::Privacy));
        }
        494 => {
            let Some(p) = p else { return };
            app.wins.select(p);
            eval(
                private_settings_view(app),
                "private-the-settings-page-has-no-clear-browsing-data",
                PRIVATE_CLEAR_ROW_JS,
                |r| {
                    check("private-the-settings-page-has-no-clear-browsing-data", r == "true", &r);
                },
            );
        }
        495 => {
            let Some(p) = p else { return };
            app.wins.select(p);
            crate::overlay::close(app);
            app.wins.select(WinId::FIRST);
            app.close_window(p);
            check(
                "private-the-second-private-window-closes-too",
                app.wins.len() == 1 && private_window(app).is_none() && !app.quit,
                format!("{} windows", app.wins.len()),
            );
            // Two tabs for the finale.
            app.foreground = None;
            close_extra_tabs(app);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        _ => {}
    }
}

// ---- The new tab page's site icons (suite `newtab`) ----

/// An address on the server of the page with an icon (`remember("icon-port")`).
fn icon_page_url(path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", recall("icon-port"))
}

/// An address on the server of the page without one.
fn plain_page_url(path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", recall("plain-port"))
}

/// The sites (`history::site_of`) of the two servers: another port is
/// another site.
fn icon_site() -> String {
    format!("127.0.0.1:{}", recall("icon-port"))
}

fn plain_site() -> String {
    format!("127.0.0.1:{}", recall("plain-port"))
}

/// A local server on 127.0.0.1 for the icon steps: `/with-icon` is a page
/// that links `/icon.png`, a 16x16 PNG; `/no-icon` links nothing; anything
/// else is a 404 (also the `/favicon.ico` WebView2 asks every page for, so a
/// page that links no icon has none). Nothing is fetched from the internet.
/// Returns its port.
fn serve_icon_pages() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    serve_each(listener, |mut s| {
        use std::io::Read as _;
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match s.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        let target = text.split(' ').nth(1).unwrap_or("");
        if target.is_empty() {
            // One of the spare connections WebView2 opens and sends nothing on.
            return;
        }
        let (status, kind, body) = if target.starts_with("/with-icon") {
            let page = "<!doctype html><title>Icon</title><link rel=\"icon\" href=\"/icon.png\"><body>icon</body>";
            ("200 OK", "text/html", page.as_bytes().to_vec())
        } else if target.starts_with("/no-icon") {
            ("200 OK", "text/html", b"<!doctype html><title>Plain</title><body>plain</body>".to_vec())
        } else if target.starts_with("/icon.png") {
            ("200 OK", "image/png", icon_png_bytes())
        } else {
            ("404 Not Found", "text/plain", b"not found".to_vec())
        };
        let _ = write!(
            s,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = s.write_all(&body);
    });
    Some(port)
}

/// `ICON_PNG` as the bytes of its PNG.
fn icon_png_bytes() -> Vec<u8> {
    ICON_PNG.strip_prefix(crate::native::PNG_DATA_PREFIX).and_then(crate::extensions::base64_decode).unwrap_or_default()
}

/// What the new tab page's tiles show for the two sites the steps visited:
/// `icon` (the page with an icon: `img`, its alt text is empty, its `src` is
/// a PNG `data:` URL, and the image decoded) and `plain` (the page without
/// one: `letter` and the letter), or `none` for a tile that is not there.
fn newtab_icons_js() -> String {
    format!(
        "(() => {{ const tiles = [...document.querySelectorAll('#xb-sites a.tile')]; \
         const of = (h) => tiles.find((a) => a.href.startsWith(h)); \
         const shows = (a) => {{ if (!a) return 'none'; const img = a.querySelector('.icon img'); \
           if (!img) return 'letter|' + a.querySelector('.icon').textContent; \
           return ['img', img.getAttribute('alt') === '', \
             (img.getAttribute('src') || '').startsWith('data:image/png;base64,'), \
             img.complete && img.naturalWidth > 0].join('|'); }}; \
         return 'icon=' + shows(of('http://{icon}/')) + ';plain=' + shows(of('http://{plain}/')); }})()",
        icon = icon_site(),
        plain = plain_site()
    )
}

fn newtab_gate(n: u32) -> Option<Gate> {
    Some(match n {
        // The suite starts from one window with a loaded tab (`enter`, or what
        // `private-window` left: a second, blank tab, which the step closes).
        496 => Gate::app(|app| app.wins.len() == 1 && idle(app) && answered()),
        // The page with an icon is loaded, and WebView2's icon for it reached the cache.
        497 => Gate::app(|app| loaded(app, &icon_page_url("/with-icon")) && app.icons.get(&icon_site()).is_some()),
        498 => Gate::app(|app| loaded(app, &plain_page_url("/no-icon"))),
        // The new tab page is drawn, with the icon decoded in its first tile.
        499 => Gate::app(|app| active_url(app) == crate::url::BLANK && idle(app) && answered())
            .and(in_page(newtab_icons_js, |r| field(r, "icon") == "img|true|true|true" && field(r, "plain") != "none")),
        500 => Gate::app(|_| answered()),
        _ => return None,
    })
}

fn newtab_icons_step(app: &mut App, n: u32) {
    app.wins.select(WinId::FIRST);
    match n {
        496 => {
            // Its own start: one tab, no overlay, whatever the suite before left.
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            let (with_icon, plain) = (serve_icon_pages(), serve_icon_pages());
            check(
                "newtab-icons-test-servers-started",
                with_icon.is_some() && plain.is_some(),
                format!("{with_icon:?} {plain:?}"),
            );
            remember("icon-port", with_icon.map_or(0, i64::from));
            remember("plain-port", plain.map_or(0, i64::from));
            // Nothing from the steps before: the two pages below are the
            // history, and the only sites with an icon.
            app.clear_history();
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(icon_page_url("/with-icon"))));
        }
        497 => {
            let icon = app.icons.get(&icon_site());
            check(
                "visited-page-icon-is-kept-for-its-site",
                icon.as_deref().is_some_and(|u| u.starts_with(crate::native::PNG_DATA_PREFIX)),
                format!("{} icon(s) kept, for {}: {:?}", app.icons.len(), icon_site(), icon.map(|u| u.len())),
            );
            // Another site, a page that links no icon: WebView2 may still hold
            // the first page's icon address when this load completes.
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(plain_page_url("/no-icon"))));
        }
        498 => {
            let tab = app.win().tabs.active().and_then(|id| app.win().tabs.get(id));
            check(
                "page-without-an-icon-gets-no-icon-from-the-page-before",
                app.icons.get(&plain_site()).is_none()
                    && app.icons.get(&icon_site()).is_some()
                    && app.icons.len() == 1
                    && tab.is_some_and(|t| t.favicon.is_none()),
                format!(
                    "{} icon(s) kept, for the plain site {}, tab icon {:?}",
                    app.icons.len(),
                    app.icons.get(&plain_site()).is_some(),
                    tab.map(|t| t.favicon.is_some())
                ),
            );
            // The finale needs two tabs: this one and the new tab page.
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        499 => {
            page_eval(app, "newtab-icon-tiles", &newtab_icons_js(), |r| {
                check("newtab-tile-shows-the-sites-icon", field(&r, "icon") == "img|true|true|true", &r);
                check("newtab-tile-without-an-icon-keeps-its-letter", field(&r, "plain") == "letter|1", &r);
            });
            page_eval(app, "newtab-layout", NEWTAB_LOOK_JS, |r| {
                check(
                    "newtab-page-is-a-centred-column-with-a-pill-box-and-round-tiles",
                    field(&r, "word") == "Taser"
                        && ["pill", "glass", "centred", "round", "cell", "sr", "label"]
                            .iter()
                            .all(|k| field(&r, k) == "true"),
                    &r,
                );
            });
        }
        500 => {
            // The file is there, with a copy of it the store would keep and
            // two others it may leave: what clearing must not leave behind.
            let file = app.icons.path();
            let written = app.icons.flush_now(Duration::from_secs(5));
            let copies: Vec<std::path::PathBuf> = file
                .iter()
                .flat_map(|f| [".bak", ".bak.tmp", ".corrupt"].map(|suffix| crate::store::sibling(f, suffix)))
                .collect();
            let live = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
            for copy in &copies {
                let _ = std::fs::write(copy, &live);
            }
            let planted = copies.iter().all(|c| c.exists()) && live.contains("\"png\"");
            app.clear_history();
            let cleared = app.icons.flush_now(Duration::from_secs(5));
            check(
                "clearing-history-clears-the-site-icons",
                app.icons.len() == 0 && app.icons.get(&icon_site()).is_none() && app.history.pages() == 0,
                format!("{} icon(s), {} page(s)", app.icons.len(), app.history.pages()),
            );
            let after = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
            check(
                "clearing-history-removes-the-icon-file-copies",
                written && planted && cleared && copies.iter().all(|c| !c.exists()) && !after.contains("\"png\""),
                format!(
                    "written {written}, planted {planted}, cleared {cleared}, left: {:?}, file: {after}",
                    copies.iter().filter(|c| c.exists()).collect::<Vec<_>>()
                ),
            );
        }
        _ => {}
    }
}

// ---- A page's own windows (suite `popups`) ----

/// The page that opens windows (`/opener?peer=PORT`: the other server's
/// port). A click on it opens the window with features; `__open` opens the
/// others; every message it gets is kept in `__msgs` with the sender's origin
/// and whether the sender is the window `window.open` returned. Its load-time
/// script opens a window without a click: that is refused and returns null.
const POPUP_OPENER_PAGE: &str = r#"<!doctype html><title>Opener</title><body style="margin:0">
<button style="position:fixed;left:0;top:0;width:100%;height:50%;font-size:40px">open</button>
<iframe id=f style="position:fixed;left:0;top:50%;width:100%;height:50%;border:0"></iframe>
<script>
var child = 'http://127.0.0.1:' + new URLSearchParams(location.search).get('peer') + '/child';
window.__msgs = [];
window.__w = null;
window.__ret = 'none';
addEventListener('message', function (e) {
  window.__msgs.push(JSON.stringify({ d: e.data, o: e.origin, same: e.source === window.__w }));
});
window.__open = function (how) {
  if (how === 'features') window.__w = window.open(child, 'xbpopup', 'width=480,height=640');
  else if (how === 'noopener') window.__ret = String(window.open(child + '?noopener', '_blank', 'noopener'));
  else if (how === 'utm') window.__ret = String(window.open(child + '?keep=1&utm_source=a', 'xbutm'));
  else if (how === 'plain') window.__ret = String(window.open(child + '?plain', 'xbplain'));
  else if (how === 'hang') window.__w = window.open(child.replace('/child', '/hang'), 'xbhang');
};
document.querySelector('button').onclick = function () { window.__open('features'); };
window.__auto = String(window.open(child + '?auto', 'xbauto'));
document.getElementById('f').src = child.replace('/child', '/frame');
</script>"#;

/// The window it opens: it tells its opener it is there (its name and query
/// with it), closes itself when told to, and shows in its title whether it
/// has an opener when asked (`?noopener`).
const POPUP_CHILD_PAGE: &str = r#"<!doctype html><title>Child</title><body>child
<script>
if (location.search.indexOf('noopener') >= 0) document.title = 'opener:' + (window.opener === null ? 'none' : 'present');
if (window.opener) window.opener.postMessage({ hello: true, name: window.name, q: location.search }, '*');
addEventListener('message', function (e) { if (e.data === 'bye') window.close(); });
</script>"#;

/// The page in the opener's frame (the other server's origin): a click on it
/// opens the window from the frame, and what the window says to its opener (the
/// frame) is passed on to the page, as Google's button frame does.
const POPUP_FRAME_PAGE: &str = r#"<!doctype html><title>Frame</title><body style="margin:0">
<button style="position:fixed;inset:0;font-size:40px">open from a frame</button>
<script>
var w = null;
document.querySelector('button').onclick = function () {
  w = window.open(location.origin + '/child?frame', 'xbframe', 'width=480,height=640');
};
addEventListener('message', function (e) { if (w && e.source === w) parent.postMessage({ relay: e.data }, '*'); });
</script>"#;

/// A local server on 127.0.0.1 with the three pages above (`/opener`, `/child`, `/frame`;
/// `/hang` is never answered, and anything else is a 404). Two of them are two origins, as a site and its
/// sign-in page are. Returns its port.
fn serve_popup_pages() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    serve_each(listener, |mut s| {
        use std::io::Read as _;
        let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 2048];
        while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match s.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        let target = text.split(' ').nth(1).unwrap_or("");
        if target.is_empty() {
            // One of the spare connections WebView2 opens and sends nothing on.
            return;
        }
        popup_hits().push(target.to_string());
        if target.starts_with("/hang") {
            // Held until the browser gives the connection up.
            let _ = s.set_read_timeout(None);
            while matches!(s.read(&mut chunk), Ok(1..)) {}
            return;
        }
        let (status, kind, body) = if target.starts_with("/opener") {
            ("200 OK", "text/html", POPUP_OPENER_PAGE)
        } else if target.starts_with("/child") {
            ("200 OK", "text/html", POPUP_CHILD_PAGE)
        } else if target.starts_with("/frame") {
            ("200 OK", "text/html", POPUP_FRAME_PAGE)
        } else {
            ("404 Not Found", "text/plain", "not found")
        };
        let _ = write!(
            s,
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    Some(port)
}

/// The request targets the popup servers were asked for, in order.
static POPUP_HITS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn popup_hits() -> std::sync::MutexGuard<'static, Vec<String>> {
    POPUP_HITS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An address on the first popup server, the one with the opener page.
fn popup_url_a(path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", recall("pop-a"))
}

/// An address on the second, where the windows open.
fn popup_url_b(path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", recall("pop-b"))
}

/// The opener page's address, naming the second server as its peer.
fn popup_opener_url() -> String {
    popup_url_a(&format!("/opener?peer={}", recall("pop-b")))
}

/// The webview of the tab `id` in whichever window has it.
fn view_of_tab(app: &App, id: TabId) -> Option<&wry::WebView> {
    app.wins.iter().find_map(|(_, w)| w.views.iter().find(|(t, _)| *t == id).map(|(_, v)| v))
}

/// The opener page's webview (`remember("pop-opener")`).
fn popup_opener_view(app: &App) -> Option<&wry::WebView> {
    view_of_tab(app, recall("pop-opener") as TabId)
}

/// The window the opener opened is gone, and the opener sees it closed.
fn popup_closed_gate() -> Gate {
    Gate::app(|app| answered() && app.wins.iter().all(|(_, w)| w.tabs.get(recall("pop-tab") as TabId).is_none()))
        .and(Script { view: popup_opener_view, js: || "String(window.__w.closed)".to_string(), ok: |r| r == "true" })
}

/// The window the opener opened has loaded its page and told the opener it is
/// there (one message).
fn popup_said_hello() -> Script {
    Script { view: popup_opener_view, js: || "String(window.__msgs.length)".to_string(), ok: |r| r == "1" }
}

fn popups_gate(n: u32) -> Option<Gate> {
    Some(match n {
        // One window, one loaded tab (`enter`, or what `newtab` left: a second, blank tab).
        501 => Gate::app(|app| app.wins.len() == 1 && idle(app) && answered()),
        502 => Gate::app(|app| loaded(app, &popup_url_a("/opener"))),
        // The window opened by the click is there and has said so.
        503 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("pop-len") + 1
                && app.win().tabs.active() != Some(recall("pop-opener") as TabId)
                && active_url(app).starts_with(&popup_url_b("/child"))
        })
        .and(popup_said_hello()),
        // The window at an address that never answers is there and has asked for it.
        505 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("pop-len") + 1
                && app.win().tabs.active() != Some(recall("pop-opener") as TabId)
                && popup_hits().iter().any(|t| t.starts_with("/hang"))
        }),
        504 | 506 => popup_closed_gate(),
        // The noopener window's page has set its title.
        507 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("pop-len") + 1 && active_title(app).starts_with("opener:")
        }),
        // The window a click in a frame of another origin opened has loaded and said so.
        508 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("pop-len") + 1
                && active_url(app).starts_with(&popup_url_b("/child?frame"))
                && idle(app)
        })
        .and(popup_said_hello()),
        // The window opened at an address with a tracking parameter is the cleaned page, loaded.
        509 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("pop-len") + 1
                && active_url(app).starts_with(&popup_url_b("/child?keep=1"))
                && idle(app)
        }),
        // The page's `window.open` has come back (with null, the request refused).
        510 => Gate::script(Script { view: popup_opener_view, js: || "window.__ret".to_string(), ok: |r| r != "none" }),
        // The window the request that could not be held opened has loaded.
        511 => Gate::app(|app| {
            app.win().tabs.len() as i64 == recall("pop-len") + 1
                && active_url(app).starts_with(&popup_url_b("/child?plain"))
                && idle(app)
        }),
        512 => Gate::app(|app| app.wins.len() == 2 && private_ready(app) && answered()),
        513 => Gate::app(|app| private_window(app).is_some_and(|p| page_is_in(app, p, "/opener", "Opener"))),
        514 => Gate::app(|app| {
            private_window(app).is_some_and(|p| {
                tab_count(app, p) as i64 == recall("pop-len") + 1 && page_is_in(app, p, "/child", "Child")
            })
        })
        .and(popup_said_hello()),
        515 => Gate::app(|_| answered()),
        _ => return None,
    })
}

fn popups_step(app: &mut App, n: u32) {
    app.wins.select(WinId::FIRST);
    let opener = recall("pop-opener") as TabId;
    let len = recall("pop-len") as usize;
    let b = recall("pop-b");
    match n {
        501 => {
            // Its own start: one tab, no overlay, whatever the suite before left.
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            let (a, b) = (serve_popup_pages(), serve_popup_pages());
            check("popup-test-servers-started", a.is_some() && b.is_some(), format!("{a:?} {b:?}"));
            remember("pop-a", a.map_or(0, i64::from));
            remember("pop-b", b.map_or(0, i64::from));
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(popup_opener_url())));
        }
        502 => {
            let Some(tab) = app.win().tabs.active() else { return };
            remember("pop-opener", i64::from(tab));
            // A tab to the right of the opener, so that the order is opener,
            // window, other: closing the window must return to the opener,
            // not to the tab on its right.
            press(app, vk::T, CTRL);
            remember("pop-other", app.win().tabs.active().map_or(0, i64::from));
            app.activate(tab);
            remember("pop-len", app.win().tabs.len() as i64);
            // Its own load-time script asked for a window with no click.
            eval(app.view(tab), "popup-without-a-click-returns-null", "window.__auto", |r| {
                check("popup-without-a-click-returns-null", r == "null", &r);
            });
            check(
                "popup-without-a-click-opens-no-tab",
                app.win().tabs.len() as i64 == recall("pop-len"),
                app.win().tabs.to_json(),
            );
            // A real click: window.open with a size, as a sign-in button does.
            if let Some(v) = app.view(tab) {
                cdp_click(v, 200.0, 200.0);
            }
        }
        503 => {
            let popup = app.win().tabs.active();
            remember("pop-tab", popup.map_or(0, i64::from));
            let linked = popup.and_then(|id| app.win().tabs.get(id)).is_some_and(|t| {
                t.opener == Some(opener) && t.url.starts_with(&popup_url_b("/child")) && t.url != popup_opener_url()
            });
            check(
                "popup-window-open-opens-a-tab-after-its-opener",
                app.win().tabs.len() == len + 1 && popup != Some(opener) && linked,
                app.win().tabs.to_json(),
            );
            eval(
                app.view(opener),
                "popup-window-open-returns-the-window",
                "typeof window.__w + ';' + window.__w.closed",
                |r| {
                    check("popup-window-open-returns-the-window", r == "object;false", &r);
                },
            );
            // The window's own script saw `window.opener` and posted to it;
            // the message came from the window `window.open` returned.
            eval(app.view(opener), "popup-window-has-its-opener-and-posts-back", "window.__msgs[0]", move |r| {
                check(
                    "popup-window-has-its-opener-and-posts-back",
                    r.contains(r#""hello":true"#)
                        && r.contains(r#""name":"xbpopup""#)
                        && r.contains(&format!(r#""o":"http://127.0.0.1:{b}""#))
                        && r.contains(r#""same":true"#),
                    &r,
                );
            });
            // The tab's own hooks are on the webview it handed over: the
            // host bridge is off, and the start-up script ran in the window's
            // first page (it removes `Keyboard.prototype.lock`).
            check(
                "popup-window-is-hardened-like-any-tab",
                app.active_view().and_then(crate::native::host_bridge) == Some((false, false)),
                format!("{:?}", app.active_view().and_then(crate::native::host_bridge)),
            );
            page_eval(
                app,
                "popup-window-ran-the-tabs-start-up-script",
                "typeof navigator.keyboard + ';' + typeof (navigator.keyboard && navigator.keyboard.lock)",
                |r| {
                    check("popup-window-ran-the-tabs-start-up-script", r == "object;undefined", &r);
                },
            );
            // Back the other way: the opener tells it to close itself.
            eval(
                app.view(opener),
                "popup-opener-posts-to-the-window",
                "window.__w.postMessage('bye', '*'); 'sent'",
                |r| {
                    check("popup-opener-posts-to-the-window", r == "sent", &r);
                },
            );
        }
        504 => {
            let popup = recall("pop-tab") as TabId;
            check(
                "popup-closing-itself-closes-its-tab",
                app.win().tabs.get(popup).is_none() && app.view(popup).is_none() && app.win().tabs.len() == len,
                app.win().tabs.to_json(),
            );
            // The page that was in front when the window opened is in front
            // again, not the tab on its right (order: opener, window, other).
            let other = recall("pop-other") as TabId;
            check(
                "popup-closing-itself-returns-to-its-opener",
                app.win().tabs.active() == Some(opener)
                    && app.win().tabs.active() != Some(other)
                    && app.win().tabs.get(other).is_some()
                    && only_active_visible(app),
                format!("active {:?}, opener {opener}, other {other}", app.win().tabs.active()),
            );
            eval(app.view(opener), "popup-opener-sees-the-window-closed", "String(window.__w.closed)", |r| {
                check("popup-opener-sees-the-window-closed", r == "true", &r);
            });
            // Again, at an address that never answers, with the opener closing it.
            page_js(app, "window.__open('hang')");
        }
        505 => {
            let popup = app.win().tabs.active();
            remember("pop-tab", popup.map_or(0, i64::from));
            check(
                "popup-a-second-window-is-linked-too",
                popup.and_then(|id| app.win().tabs.get(id)).is_some_and(|t| t.opener == Some(opener))
                    && app.win().tabs.len() == len + 1,
                app.win().tabs.to_json(),
            );
            // Its page has not arrived, so the opener can still write into the
            // blank page there: nothing drawn may name the address it asked for.
            check(
                "popup-before-its-page-arrives-the-bar-names-no-address",
                popup
                    .and_then(|id| app.win().tabs.get(id))
                    .is_some_and(|t| t.url == crate::url::BLANK && t.address() == popup_url_b("/hang"))
                    && !app.win().tabs.to_json().contains("/hang"),
                app.win().tabs.to_json(),
            );
            eval(
                app.view(opener),
                "popup-before-its-page-arrives-is-reachable-by-the-opener",
                "window.__w.location.href",
                |r| {
                    check("popup-before-its-page-arrives-is-reachable-by-the-opener", r == "about:blank", &r);
                },
            );
            eval(app.view(opener), "popup-opener-asks-to-close-the-window", "window.__w.close(); 'asked'", |r| {
                check("popup-opener-asks-to-close-the-window", r == "asked", &r);
            });
        }
        506 => {
            let popup = recall("pop-tab") as TabId;
            check(
                "popup-the-opener-can-close-the-window-and-its-tab",
                app.win().tabs.get(popup).is_none()
                    && app.view(popup).is_none()
                    && app.win().tabs.len() == len
                    && app.win().tabs.active() == Some(opener)
                    && app.win().tabs.get(recall("pop-other") as TabId).is_some(),
                app.win().tabs.to_json(),
            );
            page_js(app, "window.__open('noopener')");
        }
        507 => {
            check("popup-noopener-window-has-no-opener", active_title(app) == "opener:none", active_title(app));
            eval(app.view(opener), "popup-noopener-open-returns-null", "window.__ret", |r| {
                check("popup-noopener-open-returns-null", r == "null", &r);
            });
            // A click in a frame of another origin, which is where Google's
            // sign-in button is: the window is the frame's.
            close_extra_tabs(app);
            remember("pop-len", app.win().tabs.len() as i64);
            page_js(app, "window.__msgs.length = 0");
            if let Some(v) = app.view(opener) {
                cdp_click(v, 200.0, 600.0);
            }
        }
        508 => {
            let popup = app.win().tabs.active();
            check(
                "popup-from-a-frame-of-another-origin-is-a-linked-tab",
                popup.and_then(|id| app.win().tabs.get(id)).is_some_and(|t| t.opener == Some(opener))
                    && app.win().tabs.len() == len + 1,
                app.win().tabs.to_json(),
            );
            // The window's opener is the frame: it relayed the message to the page.
            eval(app.view(opener), "popup-from-a-frame-posts-back-to-the-frame", "window.__msgs[0]", |r| {
                check(
                    "popup-from-a-frame-posts-back-to-the-frame",
                    r.contains(r#""relay":{"#) && r.contains(r#""name":"xbframe""#) && r.contains(r#""q":"?frame""#),
                    &r,
                );
            });
            close_extra_tabs(app);
            // An address privacy would clean (a tracking parameter): the
            // request must never reach the server as the page asked. The
            // setting is on here whatever the suites before left (`settings`
            // turns it off): put back in the next step.
            crate::privacy::set(app.settings.value.https_only, true, app.settings.value.gpc);
            page_js(app, "window.__ret = 'none'; window.__open('utm')");
        }
        509 => {
            let s = &app.settings.value;
            crate::privacy::set(s.https_only, s.strip_params, s.gpc);
            let cleaned = popup_url_b("/child?keep=1");
            let hits: Vec<String> = popup_hits().iter().filter(|t| t.starts_with("/child?keep=1")).cloned().collect();
            check(
                "popup-tracking-parameter-never-reaches-the-server",
                !hits.is_empty() && hits.iter().all(|t| !t.contains("utm_")) && active_url(app) == cleaned,
                format!("requests {hits:?}, tab {}", active_url(app)),
            );
            // Privacy beats the link: the page got null, the tab has no opener window.
            let tabs_ok = app.win().tabs.len() == len + 1;
            eval(app.view(opener), "popup-with-a-cleaned-address-opens-an-unlinked-tab", "window.__ret", move |r| {
                check("popup-with-a-cleaned-address-opens-an-unlinked-tab", r == "null" && tabs_ok, &r);
            });
            close_extra_tabs(app);
            // A request whose opener is gone when the app gets to it.
            crate::native::refuse_next_window();
            page_js(app, "window.__ret = 'none'; window.__open('plain')");
        }
        510 => {
            let tabs_ok = app.win().tabs.len() == len;
            eval(app.view(opener), "popup-dropped-request-gives-the-page-null-and-no-tab", "window.__ret", move |r| {
                check("popup-dropped-request-gives-the-page-null-and-no-tab", r == "null" && tabs_ok, &r);
            });
            // A request that cannot be held (no room).
            crate::native::override_held_max(Some(0));
            page_js(app, "window.__ret = 'none'; window.__msgs.length = 0; window.__open('plain')");
        }
        511 => {
            crate::native::override_held_max(None);
            let tabs_ok = app.win().tabs.len() == len + 1;
            eval(
                app.view(opener),
                "popup-request-with-no-room-opens-an-unlinked-tab",
                "window.__ret + ';' + window.__msgs.length",
                move |r| {
                    check("popup-request-with-no-room-opens-an-unlinked-tab", r == "null;0" && tabs_ok, &r);
                },
            );
            close_extra_tabs(app);
            // The same in a private window: its window must be of its profile.
            app.foreground = Some(true);
            press(app, vk::N, CTRL_SHIFT);
        }
        512 => {
            let Some(p) = private_window(app) else { return };
            app.handle(UserEvent::Ui(p, UiCommand::Navigate(popup_opener_url())));
        }
        513 => {
            let Some(p) = private_window(app) else { return };
            let Some(tab) = app.wins.get(p).and_then(|w| w.tabs.active()) else { return };
            remember("pop-opener", i64::from(tab));
            remember("pop-len", tab_count(app, p) as i64);
            remember("pop-first-tabs", tab_count(app, WinId::FIRST) as i64);
            if let Some(v) = view_in(app, p) {
                cdp_click(v, 200.0, 200.0);
            }
        }
        514 => {
            let Some(p) = private_window(app) else { return };
            let linked = tab_of(app, p).is_some_and(|t| t.opener == Some(opener));
            let private = view_in(app, p).is_some_and(|v| {
                crate::native::is_private(v) && crate::native::profile_name(v).as_deref() == Some("XbPrivate")
            });
            check(
                "popup-from-a-private-tab-is-a-linked-private-tab",
                linked && private && tab_count(app, WinId::FIRST) as i64 == recall("pop-first-tabs"),
                format!(
                    "linked {linked}, private {private}, {} tabs in the first window",
                    tab_count(app, WinId::FIRST)
                ),
            );
            eval(popup_opener_view(app), "popup-private-window-posts-back-to-its-opener", "window.__msgs[0]", |r| {
                check(
                    "popup-private-window-posts-back-to-its-opener",
                    r.contains(r#""hello":true"#) && r.contains(r#""same":true"#),
                    &r,
                );
            });
        }
        515 => {
            let Some(p) = private_window(app) else { return };
            app.close_window(p);
            check(
                "popup-the-private-window-closes-with-its-popup",
                app.wins.len() == 1 && private_window(app).is_none() && !app.quit,
                format!("{} windows", app.wins.len()),
            );
            // Two tabs for the finale.
            app.foreground = None;
            close_extra_tabs(app);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        _ => {}
    }
}

// ---- Where a click at the top of the tab bar lands (suite `tab-hit`) ----

/// What the strip's points (`document.elementFromPoint`) belong to, for the
/// selected tab and its close button: `sel` (there is one, with a close
/// button), `res_hidden` (the resize handles are off, as in a maximized
/// window), `tabs` (how many the strip has) and `above` (how many of them own
/// the point at their middle in the top row, y = 0), `handle_mid` and
/// `handle_close` (that point, and the one straight above the close button's
/// glyph, are in `#resizer`), `close_top`, `close_y3` and `close_bottom` (the
/// points above the glyph at y = 0 and y = 3, and in the tab bar's last row,
/// are the close button's), `close_size` and `glyph`. And what the close
/// button's hit area must leave alone, for the first of two tabs: `handle_y2`
/// (y = 2 above the selected tab's glyph and at its middle is in `#resizer`),
/// `left_of_close` (3 px left of the first tab's button at y = 18 is in that
/// tab, not the button) and `next_column` (the first pixel column of the tab
/// to its right, at y = 3 (0 where the handles are hidden), 18 and the bar's
/// last row, is in that tab).
fn tab_hit_js() -> String {
    "(() => { const at = (x, y) => document.elementFromPoint(x, y); \
     const tabs = [...document.querySelectorAll('#tablist [role=tab]')]; \
     const sel = tabs.find((t) => t.getAttribute('aria-selected') === 'true'); \
     const close = sel && sel.querySelector('.close'); \
     const g = close && close.querySelector('svg').getBoundingClientRect(); \
     const c = close && close.getBoundingClientRect(); \
     const gx = g ? g.left + g.width / 2 : -1, last = document.getElementById('tabbar').getBoundingClientRect().height - 1; \
     const mid = (t) => { const r = t.getBoundingClientRect(); return r.left + r.width / 2; }; \
     const own = (t, e) => !!e && t.contains(e); \
     const hidden = document.getElementById('resizer').hidden; \
     const first = tabs[0], next = tabs[1], fc = first && first.querySelector('.close'); \
     const fb = fc && fc.getBoundingClientRect(), nl = next ? next.getBoundingClientRect().left : -1; \
     const inR = (e) => !!e && !!e.closest('#resizer'); \
     return [`sel=${!!close}`, `res_hidden=${document.getElementById('resizer').hidden}`, `tabs=${tabs.length}`, \
     `above=${tabs.filter((t) => own(t, at(mid(t), 0))).length}`, \
     `handle_mid=${!!sel && !!at(mid(sel), 0) && !!at(mid(sel), 0).closest('#resizer')}`, \
     `handle_close=${!!close && !!at(gx, 0) && !!at(gx, 0).closest('#resizer')}`, \
     `close_top=${!!close && own(close, at(gx, 0))}`, `close_y3=${!!close && own(close, at(gx, 3))}`, \
     `close_bottom=${!!close && own(close, at(gx, last))}`, \
     `handle_y2=${!!close && inR(at(gx, 2)) && inR(at(mid(sel), 2))}`, \
     `left_of_close=${!!fc && own(first, at(fb.left - 3, 18)) && !own(fc, at(fb.left - 3, 18))}`, \
     `next_column=${!!next && [hidden ? 0 : 3, 18, last].every((y) => own(next, at(nl, y)))}`, \
     `close_size=${c ? c.width + 'x' + c.height : 'none'}`, `glyph=${g ? g.width + 'x' + g.height : 'none'}`].join(';'); })()"
        .to_string()
}

/// The strip has drawn a selected tab with its close button, and the resize
/// handles are hidden or shown as `hidden` says.
fn tab_hit_drawn(r: &str, hidden: bool) -> bool {
    field(r, "sel") == "true" && num(r, "tabs") >= 1.0 && field(r, "res_hidden") == hidden.to_string()
}

fn tab_hit_gate(n: u32) -> Option<Gate> {
    Some(match n {
        // A restored window (`enter`, or what `popups` left), and its strip drawn.
        516 => Gate::app(|app| !app.win().window.is_maximized() && laid_out_now(app) && answered())
            .and(in_ui(tab_hit_js, |r| tab_hit_drawn(r, false))),
        // The window (step 516) is maximized, the resize handles are gone.
        517 => Gate::app(|app| app.win().window.is_maximized() && laid_out_now(app) && answered())
            .and(in_ui(tab_hit_js, |r| tab_hit_drawn(r, true) && num(r, "tabs") >= 2.0)),
        _ => return None,
    })
}

// ------------------------------------------------ address bar completion
//
// The address bar's inline completion and the suggestion rows' icons and
// search row (`history::completion`, `overlay::suggest`, `ui/js/suggest.js`).
// Steps 518 to 535; the finale follows them. The suite starts from one tab of
// its own making and ends with two, which the finale closes.

/// What the address input holds: its text and selection, and whether it has focus.
const ADDRESS_JS: &str = "(() => { const a = document.getElementById('address'); \
    return `value=${a.value};start=${a.selectionStart};end=${a.selectionEnd};focus=${document.activeElement === a}`; })()";

/// The suggestion rows' first element (the icon) and its size, and the last row.
const ROW_ICONS_JS: &str = "(() => { const rows = [...document.querySelectorAll('#suggest li')]; \
    const kind = (li) => { const c = li.firstElementChild; if (!c) return 'none'; const r = c.getBoundingClientRect(); \
    return `${c.tagName.toLowerCase()}:${Math.round(r.width)}x${Math.round(r.height)}`; }; \
    const last = rows[rows.length - 1]; \
    return `rows=${rows.length};kinds=${rows.map(kind).join(',')};searchrows=${rows.filter((li) => li.hasAttribute('data-search')).length};\
last=${last ? last.hasAttribute('data-search') : false};text=${last ? last.textContent : ''}`; })()";

/// The first suggestion row's image: whether its source is a PNG data URL, its width, and whether it decoded.
const ROW_IMAGE_JS: &str = "(() => { const img = document.querySelector('#suggest li img'); \
    return img ? `png=${img.getAttribute('src').startsWith('data:image/png;base64,')};width=${img.naturalWidth};done=${img.complete}` : 'none'; })()";

/// The search row alone: the list of text that matches nothing.
const ONLY_SEARCH_JS: &str = "(() => { const rows = [...document.querySelectorAll('#suggest li')]; \
    return `rows=${rows.length};search=${rows.filter((li) => li.hasAttribute('data-search')).length}`; })()";

/// Whether the search row is the chosen one.
const SEARCH_CHOSEN_JS: &str = "`${document.querySelector('#suggest li[data-search]')?.hasAttribute('data-sel')}`";

/// A completion that arrives after the input changed, one for another text,
/// one with the caret elsewhere, and one that fits, given straight to the
/// strip as Rust does (`xbSuggest.set`). The input holds `example.nx`, typed.
const LATE_COMPLETION_JS: &str = "(() => { const a = document.getElementById('address'); \
    const give = (t, c) => xbSuggest.set(true, null, null, -1, 1, { complete: { t, c } }); \
    give('example.n', 'et'); const other = a.value; \
    a.setSelectionRange(3, 3); give('example.nx', 'yz'); const caret = a.value; \
    a.setSelectionRange(10, 10); give('example.nx', 'yz'); \
    return `other=${other};caret=${caret};fresh=${a.value};start=${a.selectionStart};end=${a.selectionEnd}`; })()";

/// The strip's live region text.
const SUGGEST_STATUS_JS: &str = "document.getElementById('suggest-status').textContent";

/// The address input has text `value`, whatever else it shows.
fn address_has(r: &str, value: &str) -> bool {
    field(r, "value") == value
}

/// The first row of the list is for an address on example.net: the list for
/// the text typed in step 520 is drawn (it is for another host before).
fn first_row_is_example_net(r: &str) -> bool {
    field(r, "first").starts_with("https://example.net/")
}

/// Types `text` into the address bar the way a key does: an `input` event of
/// `input_type` (`insertText`, `deleteContentBackward`...), in an IME
/// composition if `composing`. `focus`: the strip's webview is given the
/// keyboard first, for a page that had it; not after a script that was just
/// queued (as `type_in_focused_address`: it would blur the address, and the
/// blur puts the page's address back in the field before the script runs).
/// Nothing is sent to the desktop.
fn type_into_address(app: &App, text: &str, input_type: &str, composing: bool, focus: bool) {
    if focus {
        let _ = app.win().ui.focus();
    }
    let mut lit = String::new();
    crate::tabs::push_json_str(&mut lit, text);
    ui_js(
        app,
        &format!(
            "(() => {{ const a = document.getElementById('address'); a.focus(); a.value = {lit}; \
             a.setSelectionRange(a.value.length, a.value.length); \
             a.dispatchEvent(new InputEvent('input', {{ bubbles: true, inputType: '{input_type}', isComposing: {composing} }})); }})()"
        ),
    );
}

/// The address of the site the completion steps end on: it answers over
/// `http` only (`testhosts::HTTP_ONLY`), and only with the `www.` in front.
const HTTP_ONLY_SITE: &str = "http://www.msftconnecttest.com/";

/// The name the search row gives the engine in the settings.
fn engine_name() -> &'static str {
    use crate::settings::Engine;
    match crate::settings::engine() {
        Engine::DuckDuckGo => "DuckDuckGo",
        Engine::Google => "Google",
        Engine::Bing => "Bing",
    }
}

fn address_bar_gate(n: u32) -> Option<Gate> {
    Some(match n {
        // One window, one loaded tab (`enter`, or what `popups` left: two tabs, which the step closes).
        518 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        // The page the suite starts on has loaded and no list is up.
        519 => Gate::app(|app| loaded(app, "https://example.org/") && overlay_closed(app) && answered()),
        // The list for the text typed is up, and the strip has completed it.
        520 => Gate::app(|app| overlay_shows(app, Mode::Suggest)).and(in_overlay(
            || SUGGEST_FIRST_JS.to_string(),
            |r| field(r, "first").starts_with("https://glyph-sample.example/"),
        )),
        521 => Gate::app(|app| overlay_shows(app, Mode::Suggest))
            .and(in_overlay(|| SUGGEST_FIRST_JS.to_string(), first_row_is_example_net)),
        // The Enter (step 521) opened the completed address and closed the list.
        522 => Gate::app(|app| loaded(app, "https://example.net/") && overlay_closed(app) && answered()),
        // The list for the text typed after a deletion is drawn: a row for example.net.
        523 | 530 => Gate::app(|app| overlay_shows(app, Mode::Suggest))
            .and(in_overlay(|| SUGGEST_FIRST_JS.to_string(), first_row_is_example_net)),
        524 => Gate::app(|app| overlay_shows(app, Mode::Suggest)).and(Script {
            view: ui_view,
            js: || ADDRESS_JS.to_string(),
            ok: |r| address_has(r, "example.net"),
        }),
        // The first Esc (step 524) took the completion back; the list is still up.
        525 => Gate::app(|app| overlay_shows(app, Mode::Suggest)).and(Script {
            view: ui_view,
            js: || ADDRESS_JS.to_string(),
            ok: |r| address_has(r, "example.n"),
        }),
        // The second Esc (step 525) closed the list.
        526 => Gate::app(overlay_closed),
        // The list for the text with a space is drawn: the search row alone.
        527 => Gate::app(|app| overlay_shows(app, Mode::Suggest))
            .and(in_overlay(|| ONLY_SEARCH_JS.to_string(), |r| field(r, "rows") == "1" && field(r, "search") == "1")),
        // The ↓ (step 527) was heard: the search row is chosen and announced.
        528 => Gate::script(Script {
            view: ui_view,
            js: || SUGGEST_STATUS_JS.to_string(),
            ok: |r| r.starts_with("Search for "),
        }),
        // The Enter (step 528) opened the search on the chosen engine.
        529 => Gate::app(|app| {
            active_url(app).starts_with(&crate::url::search_url("exam ple")) && idle(app) && overlay_closed(app)
        }),
        531 => Gate::app(|app| overlay_shows(app, Mode::Suggest))
            .and(in_overlay(|| ONLY_SEARCH_JS.to_string(), |r| field(r, "rows") == "1" && field(r, "search") == "1")),
        // The ↓ (step 531) was heard: the search row is chosen and announced.
        532 => Gate::script(Script {
            view: ui_view,
            js: || SUGGEST_STATUS_JS.to_string(),
            ok: |r| r.starts_with("Search for "),
        }),
        // The Enter (step 532) opened the box's text, `example.org`.
        533 => Gate::app(|app| loaded(app, "https://example.org/") && overlay_closed(app) && answered()),
        // The list for the site's first letters is drawn: its row is the first.
        534 => Gate::app(|app| overlay_shows(app, Mode::Suggest))
            .and(in_overlay(|| SUGGEST_FIRST_JS.to_string(), |r| field(r, "first").starts_with(HTTP_ONLY_SITE))),
        // The site has loaded, over http.
        535 => Gate::app(|app| loaded(app, HTTP_ONLY_SITE) && overlay_closed(app) && answered()),
        // Restored, with the two tabs the finale closes.
        FINAL_STEP => Gate::app(|app| {
            !app.win().window.is_maximized() && app.win().tabs.len() >= 2 && laid_out_now(app) && answered()
        }),
        _ => return None,
    })
}

fn tab_hit_step(app: &mut App, n: u32) {
    app.wins.select(WinId::FIRST);
    match n {
        516 => {
            ui_eval(app, "restored-window-top-row-is-the-resize-handle", &tab_hit_js(), |r| {
                check(
                    "restored-window-top-row-is-the-resize-handle",
                    field(&r, "handle_mid") == "true" && field(&r, "handle_close") == "true",
                    &r,
                );
                check("restored-window-rows-0-to-2-are-the-resize-handle", field(&r, "handle_y2") == "true", &r);
                check("restored-window-row-below-the-handle-is-the-close-button", field(&r, "close_y3") == "true", &r);
                check(
                    "close-button-is-24px-with-a-14px-glyph",
                    field(&r, "close_size") == "24x24" && field(&r, "glyph") == "14x14",
                    &r,
                );
            });
            // Two tabs, for the neighbour in the next step (a suite run alone
            // has one) and for the finale.
            if app.win().tabs.len() < 2 {
                app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
            }
            app.win().window.set_maximized(true);
        }
        517 => {
            ui_eval(app, "maximized-top-row-above-every-tab-belongs-to-it", &tab_hit_js(), |r| {
                check(
                    "maximized-top-row-above-every-tab-belongs-to-it",
                    num(&r, "tabs") >= 1.0 && num(&r, "above") == num(&r, "tabs"),
                    &r,
                );
                check(
                    "maximized-top-row-above-the-close-glyph-is-the-close-button",
                    field(&r, "close_top") == "true",
                    &r,
                );
                check(
                    "maximized-last-row-of-the-bar-under-the-close-glyph-is-the-close-button",
                    field(&r, "close_bottom") == "true",
                    &r,
                );
                check("close-button-hit-area-stops-3px-left-of-the-button", field(&r, "left_of_close") == "true", &r);
                check(
                    "close-button-hit-area-leaves-the-next-tabs-first-column-to-that-tab",
                    field(&r, "next_column") == "true",
                    &r,
                );
            });
            app.win().window.set_maximized(false);
        }
        _ => {}
    }
}

fn address_bar_step(app: &mut App, n: u32) {
    app.wins.select(WinId::FIRST);
    match n {
        518 => {
            // Its own start: one tab, no overlay, whatever the suite before left.
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            // A site with an icon of its own, one without, and a page to leave.
            app.history.record("https://example.net/seed-page", "Seed page", true);
            app.history.record("https://glyph-sample.example/", "Glyph sample", true);
            app.icons.record(false, "example.net", ICON_PNG);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate("https://example.org/".into())));
        }
        519 => type_into_address(app, "glyph", "insertText", false, true),
        520 => {
            ui_eval(app, "completion-fills-the-address-with-the-rest-of-the-host", ADDRESS_JS, |r| {
                check(
                    "completion-fills-the-address-with-the-rest-of-the-host",
                    address_has(&r, "glyph-sample.example") && field(&r, "focus") == "true",
                    &r,
                );
            });
            ui_eval(app, "completion-selects-only-the-rest", ADDRESS_JS, |r| {
                // "glyph" is five characters; the rest is selected up to the end.
                check("completion-selects-only-the-rest", field(&r, "start") == "5" && field(&r, "end") == "20", &r);
            });
            let name = engine_name();
            overlay_eval(app, "suggest-row-without-an-icon-shows-a-page-glyph", ROW_ICONS_JS, move |r| {
                check(
                    "suggest-row-without-an-icon-shows-a-page-glyph",
                    field(&r, "kinds").starts_with("svg:16x16,") && field(&r, "rows") == "2",
                    &r,
                );
                check(
                    "suggest-search-row-has-a-magnifier-and-names-the-engine",
                    field(&r, "last") == "true"
                        && field(&r, "searchrows") == "1"
                        && field(&r, "kinds").ends_with(",svg:16x16")
                        && field(&r, "text") == format!("glyph \u{2013} {name} search"),
                    &r,
                );
            });
            type_into_address(app, "example.n", "insertText", false, false);
        }
        521 => {
            ui_eval(app, "completion-is-worked-out-again-for-each-edit", ADDRESS_JS, |r| {
                check(
                    "completion-is-worked-out-again-for-each-edit",
                    address_has(&r, "example.net") && field(&r, "start") == "9" && field(&r, "end") == "11",
                    &r,
                );
            });
            overlay_eval(app, "suggest-row-shows-the-sites-icon", ROW_IMAGE_JS, |r| {
                check(
                    "suggest-row-shows-the-sites-icon",
                    field(&r, "png") == "true" && field(&r, "width") == "16" && field(&r, "done") == "true",
                    &r,
                );
            });
            overlay_eval(app, "suggest-row-icons-are-16-px", ROW_ICONS_JS, |r| {
                let sizes =
                    field(&r, "kinds").split(',').map(|k| k.split(':').nth(1).unwrap_or("")).collect::<Vec<_>>();
                check("suggest-row-icons-are-16-px", !sizes.is_empty() && sizes.iter().all(|s| *s == "16x16"), &r);
            });
            address_key(app, "Enter");
        }
        522 => {
            check(
                "enter-opens-the-completed-address",
                active_url(app).starts_with("https://example.net/"),
                active_url(app),
            );
            check(
                "suggest-closes-on-enter-with-a-completion",
                overlay_closed(app),
                format!("mode {:?}", app.win().overlay.mode),
            );
            // Backspace on a completion: what is left is typed, a deletion.
            type_into_address(app, "example.n", "deleteContentBackward", false, true);
        }
        523 => {
            ui_eval(app, "no-completion-after-a-deletion", ADDRESS_JS, |r| {
                check(
                    "no-completion-after-a-deletion",
                    address_has(&r, "example.n") && field(&r, "start") == "9" && field(&r, "end") == "9",
                    &r,
                );
            });
            type_into_address(app, "example.n", "insertText", false, false);
        }
        524 => address_key(app, "Escape"),
        525 => {
            ui_eval(app, "esc-first-takes-the-completion-back", ADDRESS_JS, |r| {
                check(
                    "esc-first-takes-the-completion-back",
                    address_has(&r, "example.n") && field(&r, "focus") == "true",
                    &r,
                );
            });
            check(
                "esc-first-keeps-the-list-open",
                app.win().overlay.mode == Mode::Suggest,
                format!("mode {:?}", app.win().overlay.mode),
            );
            address_key(app, "Escape");
        }
        526 => {
            check("esc-then-closes-the-list", overlay_closed(app), format!("mode {:?}", app.win().overlay.mode));
            ui_eval(app, "esc-then-keeps-the-typed-text-and-focus", ADDRESS_JS, |r| {
                check(
                    "esc-then-keeps-the-typed-text-and-focus",
                    address_has(&r, "example.n") && field(&r, "focus") == "true",
                    &r,
                );
            });
            type_into_address(app, "exam ple", "insertText", false, false);
        }
        527 => {
            ui_eval(app, "no-completion-for-text-with-a-space", ADDRESS_JS, |r| {
                check(
                    "no-completion-for-text-with-a-space",
                    address_has(&r, "exam ple") && field(&r, "start") == "8" && field(&r, "end") == "8",
                    &r,
                );
            });
            check(
                "search-row-is-the-list-when-nothing-matches",
                app.win().overlay.mode == Mode::Suggest,
                format!("mode {:?}", app.win().overlay.mode),
            );
            address_key(app, "ArrowDown");
        }
        528 => {
            ui_eval(app, "down-onto-the-search-row-keeps-the-typed-text", ADDRESS_JS, |r| {
                check("down-onto-the-search-row-keeps-the-typed-text", address_has(&r, "exam ple"), &r);
            });
            ui_eval(app, "search-row-is-announced-as-a-search", SUGGEST_STATUS_JS, |r| {
                check("search-row-is-announced-as-a-search", r == "Search for exam ple, 1 of 1", &r);
            });
            overlay_eval(app, "down-marks-the-search-row", SEARCH_CHOSEN_JS, |r| {
                check("down-marks-the-search-row", r == "true", &r);
            });
            address_key(app, "Enter");
        }
        529 => {
            let want = crate::url::search_url("exam ple");
            check(
                "search-row-opens-a-search-on-the-chosen-engine",
                active_url(app).starts_with(&want),
                active_url(app),
            );
            // An IME composition is never completed under the user's hands.
            type_into_address(app, "example.n", "insertCompositionText", true, true);
        }
        530 => {
            ui_eval(app, "no-completion-while-composing", ADDRESS_JS, |r| {
                check(
                    "no-completion-while-composing",
                    address_has(&r, "example.n") && field(&r, "start") == "9" && field(&r, "end") == "9",
                    &r,
                );
            });
            // Text no address starts with: nothing to complete, the edit is still open to a completion.
            type_into_address(app, "example.nx", "insertText", false, false);
        }
        531 => {
            ui_eval(app, "late-completion-is-applied-only-to-the-text-it-was-for", LATE_COMPLETION_JS, |r| {
                check(
                    "late-completion-is-applied-only-to-the-text-it-was-for",
                    field(&r, "other") == "example.nx"
                        && field(&r, "caret") == "example.nx"
                        && field(&r, "fresh") == "example.nxyz"
                        && field(&r, "start") == "10"
                        && field(&r, "end") == "12",
                    &r,
                );
            });
            // The search row chosen, with the strip's input holding the typed text.
            address_key(app, "ArrowDown");
        }
        532 => {
            // A late edit: the box holds other text than Rust knows, and the
            // row chosen a moment ago (the search) must not win over it.
            ui_js(
                app,
                "(() => { const a = document.getElementById('address'); a.value = 'example.org'; \
                 a.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true })); })()",
            );
        }
        533 => {
            check(
                "enter-opens-the-boxs-text-not-a-row-chosen-before-it-changed",
                active_url(app).starts_with("https://example.org/"),
                active_url(app),
            );
            // A site that answers over http only, and only with `www.`: the
            // completion must open its own address, not `https://msftconnecttest.com`.
            app.history.record("http://www.msftconnecttest.com/connecttest.txt", "Connect test", true);
            // HTTPS-only would try (and fail) https first: off for this site
            // (step 535 puts the settings' value back).
            crate::privacy::set(false, true, true);
            type_into_address(app, "msft", "insertText", false, true);
        }
        534 => {
            ui_eval(app, "completion-of-an-http-only-site-without-its-www", ADDRESS_JS, |r| {
                check(
                    "completion-of-an-http-only-site-without-its-www",
                    address_has(&r, "msftconnecttest.com") && field(&r, "start") == "4" && field(&r, "end") == "19",
                    &r,
                );
            });
            address_key(app, "Enter");
        }
        535 => {
            check(
                "enter-opens-the-address-the-completion-came-from",
                active_url(app).starts_with(HTTP_ONLY_SITE),
                active_url(app),
            );
            let s = &app.settings.value;
            crate::privacy::set(s.https_only, s.strip_params, s.gpc);
            // Two tabs for the finale.
            crate::overlay::close(app);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        _ => {}
    }
}

/// Esc, as the page tools name it.
fn pk_escape() -> u32 {
    crate::page_tools::keys::ESCAPE
}

// ---- The settings tab (suite `settings-tab`): `taser://settings` ----

/// The settings page has drawn the settings: its sidebar has a current
/// section (the page sets it when it gets the values from Rust).
const SETTINGS_DRAWN_JS: &str = "String(!!document.querySelector('[data-nav][aria-current=true]'))";

/// The section the sidebar marks (`current`) and the sections on show.
const SETTINGS_SECTION_JS: &str = "(() => { const c = document.querySelector('[data-nav][aria-current=true]'); \
    const shown = [...document.querySelectorAll('[data-section]')].filter((e) => !e.hidden).map((e) => e.dataset.section).join(','); \
    return `current=${c ? c.dataset.nav : 'none'};shown=${shown}`; })()";

/// The id of what has the focus (the heading of a section, once it was picked).
const SETTINGS_FOCUS_JS: &str = "document.activeElement ? document.activeElement.id : ''";

/// The page's landmarks and names: the list of sections is a `nav` with a name
/// and `items` entries, one of them current (`current`), the search box has a
/// name, and there is a heading and a main part.
const SETTINGS_PAGE_JS: &str = "(() => { const q = (s) => document.querySelector(s); const n = q('nav'); \
    const s = q('input[type=search]'); \
    return `nav=${!!n && !!n.getAttribute('aria-label')};items=${document.querySelectorAll('nav [data-nav]').length};\
current=${document.querySelectorAll('nav [aria-current=true]').length};search=${!!s && !!s.getAttribute('aria-label')};\
h1=${q('h1') ? q('h1').textContent : ''};main=${!!q('main')};lang=${document.documentElement.lang}`; })()";

/// Types in the search box and reads what is on show after each text: the
/// sections left, whether the "nothing found" line is up, and what the page
/// says it found. Joined by `|`: "dark", text nothing has, no text.
const SETTINGS_SEARCH_JS: &str = "(() => { const s = document.getElementById('s-search'); \
    const read = () => `shown=${[...document.querySelectorAll('[data-section]')].filter((e) => !e.hidden).map((e) => e.dataset.section).join(',')};\
none=${!document.getElementById('s-none').hidden};found=${document.getElementById('s-found').textContent}`; \
    const type = (v) => { s.value = v; s.dispatchEvent(new Event('input', { bubbles: true })); return read(); }; \
    return [type('dark'), type('zzzzz'), type('')].join('|'); })()";

/// The strip as the settings tab shows it: the tab's gear (`gear`), the
/// "Taser page" mark (`state`, `mark`) that is no button to press (`inert`),
/// the address and the tab's name.
const SETTINGS_STRIP_JS: &str = "(() => { const t = document.querySelector('.tab[aria-selected=true]'); \
    const s = document.getElementById('security'); const b = document.getElementById('site-info'); \
    const g = t && t.querySelector('.gear'); const p = t && t.querySelector('.glyph'); \
    return `gear=${!!t && t.hasAttribute('data-settings') && !!g && getComputedStyle(g).display !== 'none' \
&& getComputedStyle(p).display === 'none'};state=${s ? s.dataset.state : ''};mark=${!!s && !s.hidden};\
inert=${!!b && b.disabled};address=${document.getElementById('address').value};title=${t ? t.querySelector('.title').textContent : ''}`; })()";

/// The page's address and whether it drew the sidebar, to see it stayed.
const SETTINGS_STAYED_JS: &str =
    "`href=${location.href};drawn=${!!document.querySelector('[data-nav][aria-current=true]')}`";

/// A page of a content tab after it was told to go to the settings page.
const CONTENT_STAYED_JS: &str = "`href=${location.href};xb=${typeof window.xb};ipc=${typeof window.ipc}`";

/// The settings page's own, at the end of a run: a settings tab on `section`.
fn settings_section_is(app: &App, section: crate::settings::Section) -> bool {
    app.win().tabs.settings_tab().and_then(|id| app.win().tabs.get(id)).and_then(|t| t.settings_section())
        == Some(section)
}

/// The gates of the settings-tab suite.
fn settings_tab_gate(n: u32) -> Option<Gate> {
    use crate::settings::{Engine, Section};
    Some(match n {
        // Its own start: one tab with a page, nothing asked, the window restored.
        536 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        // The menu (step 536) is up.
        537 => Gate::app(|app| overlay_shows(app, Mode::Menu)),
        // The tab is up and its page has drawn the settings.
        538 => Gate::app(settings_shows).and(in_settings(|| SETTINGS_DRAWN_JS.to_string(), |r| r == "true")),
        // The address (step 538) switched to the tab, at its section.
        539 => Gate::app(|app| settings_shows(app) && settings_section_is(app, Section::Privacy))
            .and(in_settings(|| SETTINGS_SECTION_JS.to_string(), |r| r == "current=privacy;shown=privacy")),
        // The sidebar's click and the page's change (step 539) reached Rust, and
        // the page shows the section.
        540 => Gate::app(|app| settings_section_is(app, Section::About) && app.settings.value.engine == Engine::Bing)
            .and(in_settings(|| SETTINGS_SECTION_JS.to_string(), |r| r == "current=about;shown=about")),
        // The engine is back (step 540), and the page had time to refuse.
        541 => Gate::app(|app| app.settings.value.engine == Engine::DuckDuckGo && answered()),
        // The content page was told to go (step 541), and had time to be refused.
        542 => Gate::app(|_| answered()),
        // Ctrl+W (step 542) closed the settings tab.
        543 => Gate::app(|app| settings_gone(app) && app.win().tabs.len() == 1 && answered()),
        // Ctrl+Shift+T (step 543) brought the tab back, with its page drawn.
        544 => Gate::app(settings_shows).and(in_settings(|| SETTINGS_DRAWN_JS.to_string(), |r| r == "true")),
        // The address typed in the settings tab (step 544) has loaded in it.
        545 => Gate::app(|app| settings_gone(app) && loaded(app, "https://example.org/?from-settings") && answered()),
        // The settings tab (step 546) is up, with its page drawn.
        547 => Gate::app(settings_shows).and(in_settings(|| SETTINGS_DRAWN_JS.to_string(), |r| r == "true")),
        // "Clear browsing data" (step 547) came back.
        548 => Gate::app(|app| app.win().overlay.cleared.is_some()),
        _ => return None,
    })
}

fn settings_tab_step(app: &mut App, n: u32) {
    use crate::settings::{Engine, Section};
    app.wins.select(WinId::FIRST);
    match n {
        536 => {
            // Its own start: one tab with a page, no overlay.
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            if let Some(first) = app.win().tabs.nth(0) {
                remember("st-first", first as i64);
            }
            press(app, vk::F, ALT);
        }
        537 => overlay_click(app, "[data-item=settings]"),
        538 => {
            let title = crate::i18n::t("settings.title");
            check(
                "settings-tab-opens-from-the-menu-with-its-address-and-title",
                settings_shows(app)
                    && active_url(app) == crate::url::SETTINGS_URL
                    && active_title(app) == title
                    && app.win().tabs.len() == 2
                    && overlay_closed(app),
                format!("{}; {}; mode {:?}", tab_summary(app), settings_state(app), app.win().overlay.mode),
            );
            settings_eval(app, "settings-page-has-a-named-sidebar-and-search-box", SETTINGS_PAGE_JS, move |r| {
                check(
                    "settings-page-has-a-named-sidebar-and-search-box",
                    field(&r, "nav") == "true"
                        && field(&r, "items") == "9"
                        && field(&r, "current") == "1"
                        && field(&r, "search") == "true"
                        && field(&r, "main") == "true"
                        && field(&r, "h1") == title
                        && field(&r, "lang") == "en",
                    &r,
                );
            });
            // The address bar asks for the page at a section from another tab.
            let first = recall("st-first") as TabId;
            app.activate(first);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate("taser://settings/privacy".into())));
        }
        539 => {
            let one = app.win().tabs.settings_tabs().count() == 1;
            check(
                "settings-address-switches-to-the-open-tab-at-its-section",
                one && settings_shows(app)
                    && settings_section_is(app, Section::Privacy)
                    && app.win().tabs.len() == 2
                    && active_url(app) == crate::url::SETTINGS_URL,
                format!("{}; {}", tab_summary(app), settings_state(app)),
            );
            ui_eval(app, "settings-tab-wears-a-gear-and-the-taser-mark", SETTINGS_STRIP_JS, |r| {
                check(
                    "settings-tab-wears-a-gear-and-the-taser-mark",
                    field(&r, "gear") == "true"
                        && field(&r, "state") == "taser"
                        && field(&r, "mark") == "true"
                        && field(&r, "inert") == "true"
                        && field(&r, "address") == crate::url::display_url(crate::url::SETTINGS_URL)
                        && field(&r, "title") == crate::i18n::t("settings.title"),
                    &r,
                );
            });
            settings_eval(app, "settings-search-finds-a-setting-by-its-text", SETTINGS_SEARCH_JS, |r| {
                let parts: Vec<&str> = r.split('|').collect();
                let [dark, nothing, cleared] = parts.as_slice() else {
                    check("settings-search-finds-a-setting-by-its-text", false, &r);
                    check("settings-search-says-when-nothing-matches", false, &r);
                    check("settings-search-cleared-shows-the-section-again", false, &r);
                    return;
                };
                check(
                    "settings-search-finds-a-setting-by-its-text",
                    field(dark, "shown") == "appearance"
                        && field(dark, "none") == "false"
                        && field(dark, "found") == crate::i18n::plural("settings.found", 1, &[]),
                    &r,
                );
                check(
                    "settings-search-says-when-nothing-matches",
                    field(nothing, "shown").is_empty() && field(nothing, "none") == "true",
                    &r,
                );
                check(
                    "settings-search-cleared-shows-the-section-again",
                    field(cleared, "shown") == "privacy" && field(cleared, "none") == "false",
                    &r,
                );
            });
            // The sidebar moves the tab to a section; a change made in the
            // page reaches the app (the search engine, in another section).
            settings_click(app, "[data-nav=about]");
            settings_click(app, "input[name=s-engine][value=bing]");
        }
        540 => {
            check(
                "settings-sidebar-click-moves-the-tab-to-its-section",
                settings_section_is(app, Section::About),
                tab_summary(app),
            );
            // The page moved the focus to the heading of the section, which a
            // screen reader reads out (the click had it on the sidebar).
            settings_eval(app, "settings-section-change-moves-focus-to-its-heading", SETTINGS_FOCUS_JS, |r| {
                check("settings-section-change-moves-focus-to-its-heading", r == "sec-about", &r);
            });
            let url = crate::url::search_url("a b");
            check(
                "settings-change-in-the-tab-takes-effect",
                app.settings.value.engine == Engine::Bing
                    && crate::settings::engine() == Engine::Bing
                    && url.starts_with("https://www.bing.com/search?q=a"),
                format!("{:?}; {url}", app.settings.value.engine),
            );
            // Back to the default, and the page tries to leave itself: to a
            // site, to another page of the browser's own, and into a window.
            settings_click(app, "input[name=s-engine][value=duckduckgo]");
            settings_js(
                app,
                "location.href = 'https://example.com/'; location.href = 'http://xb.ui/index.html'; \
                 window.open('https://example.com/', '_blank');",
            );
        }
        541 => {
            settings_eval(app, "settings-page-stays-on-its-own-page", SETTINGS_STAYED_JS, |r| {
                check(
                    "settings-page-stays-on-its-own-page",
                    field(&r, "href").ends_with("/settings.html") && field(&r, "drawn") == "true",
                    &r,
                );
            });
            // A page of the web asking for the settings page is refused, and
            // it has no part of the page's scripts.
            let first = recall("st-first") as TabId;
            if let Some(v) = app.view(first) {
                let _ = v.evaluate_script("location.href = 'http://xb.ui/settings.html';");
            }
        }
        542 => {
            check(
                "settings-page-opens-no-window-and-no-tab",
                app.win().tabs.len() == 2
                    && app.wins.len() == 1
                    && active_url(app) == crate::url::SETTINGS_URL
                    && app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| !t.loading),
                tab_summary(app),
            );
            let first = recall("st-first") as TabId;
            eval(app.view(first), "content-tab-cannot-load-the-settings-page", CONTENT_STAYED_JS, |r| {
                check(
                    "content-tab-cannot-load-the-settings-page",
                    !crate::ui::is_ui_url(field(&r, "href")) && field(&r, "xb") == "undefined",
                    &r,
                );
            });
            // Ctrl+W closes the settings tab as any other.
            app.handle(UserEvent::Shortcut(here(app), Shortcut::CloseTab));
        }
        543 => {
            check(
                "settings-tab-closes-with-ctrl-w",
                settings_gone(app)
                    && app.win().tabs.len() == 1
                    && app.win().tabs.active() == Some(recall("st-first") as TabId),
                tab_summary(app),
            );
            check(
                "closed-settings-tab-is-remembered-by-its-address",
                app.closed.newest() == Some(crate::url::SETTINGS_URL),
                format!("{:?}", app.closed.newest()),
            );
            press(app, vk::T, CTRL_SHIFT);
        }
        544 => {
            check(
                "ctrl-shift-t-brings-the-settings-tab-back",
                settings_shows(app) && app.win().tabs.settings_tabs().count() == 1 && app.win().tabs.len() == 2,
                format!("{}; {}", tab_summary(app), settings_state(app)),
            );
            // What the session would keep (the file is not written when the
            // run has "clear on exit" with history on, as it has here).
            let saved = crate::session::Session::capture(&app.win().tabs).tabs;
            let urls: Vec<&str> = saved.iter().map(|t| t.url.as_str()).collect();
            check(
                "settings-tab-is-saved-in-the-session-by-its-address-only",
                urls.contains(&crate::url::SETTINGS_URL) && !urls.iter().any(|u| u.contains("settings.html")),
                format!("{urls:?}"),
            );
            // A web address typed in the settings tab makes it that page.
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate("https://example.org/?from-settings".into())));
        }
        545 => {
            check(
                "web-address-typed-in-the-settings-tab-makes-it-a-page",
                settings_gone(app) && app.win().tabs.len() == 2 && active_url(app).starts_with("https://example.org/"),
                tab_summary(app),
            );
        }
        546 => crate::settings::open(app, None),
        547 => {
            // No web page anywhere, as in a session that kept only the
            // settings tab: "Clear browsing data" has no tab of the pages'
            // profile to go through.
            let web: Vec<TabId> =
                app.win().tabs.ids().filter(|id| app.win().tabs.get(*id).is_some_and(|t| t.is_web())).collect();
            for id in web {
                app.close_tab(id, false);
            }
            app.win_mut().overlay.cleared = None;
            let tab = app.win().tabs.settings_tab();
            if let Some(tab) = tab {
                app.handle(UserEvent::SettingsPage(tab, crate::settings::SettingsCmd::ClearData));
            }
            check(
                "clear-data-with-only-a-settings-tab-goes-through-a-hidden-page",
                tab.is_some()
                    && app.content_view().is_none()
                    && app.win().tabs.len() == 1
                    && app.settings.scratch.is_some()
                    && app.settings.asking_to_clear(),
                format!("{}; scratch {}", tab_summary(app), app.settings.scratch.is_some()),
            );
        }
        548 => {
            check(
                "clear-data-with-only-a-settings-tab-is-answered-and-the-page-let-go",
                app.win().overlay.cleared == Some(true)
                    && app.settings.scratch.is_none()
                    && !app.settings.asking_to_clear(),
                format!(
                    "{:?}; scratch {}; asking {}",
                    app.win().overlay.cleared,
                    app.settings.scratch.is_some(),
                    app.settings.asking_to_clear()
                ),
            );
            // Tabs to go on with: closing a lone settings tab ends the program.
            for _ in 0..2 {
                app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
            }
            close_settings(app);
        }
        _ => {}
    }
}

/// The page that sleeps, before and after it is navigated while asleep.
const SLEEPER_URL: &str = "https://example.com/?sleep=a&icon=none";
const SLEEPER_MOVED_URL: &str = "https://example.com/?sleep=moved&icon=none";
/// The page that asks for the location.
const ASKER_URL: &str = "https://example.org/?sleep=ask&icon=none";
/// Longer than the steps between its opening and the check take.
const SLOW_URL: &str = "https://example.net/delay/10";
const IN_USE_URL: &str = "https://example.net/?sleep=active&icon=none";
/// The site of `IN_USE_URL`, which the last steps let notify.
const NOTIFY_ORIGIN: &str = "https://example.net";
const SECOND_URL: &str = "https://example.net/?sleep=second&icon=none";
/// Stands in for the minutes of the setting, which a run cannot wait.
const SHORT_SLEEP: Duration = Duration::from_millis(500);

/// Whether the page of the tab remembered as `key` is suspended, by WebView2.
fn suspended(app: &App, key: &'static str) -> bool {
    app.view(recall(key) as TabId).is_some_and(crate::native::is_suspended)
}

/// The tab remembered as `key` is awake, by the app's state and by WebView2's.
fn awake(app: &App, key: &'static str) -> bool {
    let tab = app.win().tabs.get(recall(key) as TabId);
    tab.is_some_and(|t| t.rest == Rest::Awake) && !suspended(app, key)
}

/// The tab remembered as `key` is asleep, by the app's state and by
/// WebView2's.
fn asleep(app: &App, key: &'static str) -> bool {
    let tab = app.win().tabs.get(recall(key) as TabId);
    tab.is_some_and(|t| t.rest == Rest::Asleep) && suspended(app, key)
}

/// Sets `NOTIFY_ORIGIN`'s notification permission through the tab remembered
/// as `key`; `ts-notify` becomes `mark` once WebView2 has done it.
fn set_notifications(app: &App, key: &'static str, state: i32, mark: i64) {
    let Some(v) = app.view(recall(key) as TabId) else { return };
    let kind = crate::site_info::NOTIFICATIONS;
    crate::native::set_site_permission(v, kind, NOTIFY_ORIGIN, state, move |ok| {
        remember("ts-notify", if ok { mark } else { -1 });
    });
}

fn tab_sleep_gate(n: u32) -> Option<Gate> {
    use crate::settings::Sleep;
    Some(match n {
        549 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        550 => Gate::app(|app| loaded(app, SLEEPER_URL)),
        551 => Gate::app(|app| loaded(app, ASKER_URL)),
        // WebView2 reported the request (step 551).
        552 => Gate::app(|app| app.win().tabs.get(recall("ts-ask") as TabId).is_some_and(|t| t.asked_permission)),
        553 => Gate::app(settings_shows).and(in_settings(|| SETTINGS_DRAWN_JS.to_string(), |r| r == "true")),
        554 => Gate::app(|app| app.settings.value.sleep_tabs == Sleep::Minutes5 && app.settings.value.ctrl_tab_recent),
        555 => Gate::app(|app| loaded(app, IN_USE_URL)),
        556 | 558 | 560 => Gate::app(|app| suspended(app, "ts-a")),
        557 => Gate::app(|app| tab_loaded(app, recall("ts-a") as TabId, SLEEPER_MOVED_URL)),
        559 | 562 => Gate::app(|app| awake(app, "ts-a") && answered()),
        // "Clear browsing data" (step 560) came back.
        561 => Gate::app(|app| app.win().overlay.cleared.is_some()),
        // Ctrl is up (steps 562 and 563): the loop ended the walk.
        563 | 564 => Gate::app(|app| !app.win().tabs.walking()),
        565 => Gate::app(|app| !app.win().tabs.walking() && settings_gone(app)),
        566 | 567 => Gate::app(|app| asleep(app, "ts-a") && asleep(app, "ts-used")),
        568 => Gate::app(|_| recall("ts-notify") == 1),
        // The profile was asked about the site's tab, and the other one,
        // due at the same time, sleeps.
        569 => Gate::app(|app| asleep(app, "ts-a") && app.kept_to_notify == Some(recall("ts-used") as TabId)),
        570 => Gate::app(|app| recall("ts-notify") == 2 && asleep(app, "ts-used")),
        571 => Gate::app(|app| loaded(app, SECOND_URL) && asleep(app, "ts-used")),
        572 => Gate::app(|app| overlay_shows(app, Mode::SiteInfo) && app.win().site.origin() == NOTIFY_ORIGIN).and(
            in_overlay(|| SITE_JS.to_string(), |r| field(r, "hidden") == "false" && field(r, "host") == "example.net"),
        ),
        573 => Gate::script(in_overlay(
            || SITE_JS.to_string(),
            |r| field(r, "status") == crate::i18n::t(crate::site_info::SAID_SAVED),
        )),
        _ => return None,
    })
}

/// The close question as its overlay page has drawn it.
const CLOSE_ASK_JS: &str = "(() => { const q = (id) => document.getElementById(id); \
    return `shown=${!q('close-ask').hidden};focus=${document.activeElement.id};never=${q('ca-never').checked};\
title=${q('ca-title').textContent};body=${q('ca-body').textContent}`; })()";

/// The strip's zoom indicator: `hidden`, or its text.
const STRIP_ZOOM_JS: &str = "(() => { const z = document.getElementById('zoom'); \
    return z.hidden ? 'hidden' : document.getElementById('zoom-level').textContent; })()";

/// The settings page's controls for the default zoom, the close question and
/// the save question.
const NEW_SETTINGS_JS: &str = "`zoom=${document.getElementById('s-zoom').value};\
closeask=${document.getElementById('s-closeask').checked};ask=${document.getElementById('s-askdownload').checked}`";

/// A page's pixels per CSS pixel, in thousandths: it grows with the zoom.
const PIXEL_RATIO_JS: &str = "String(Math.round(devicePixelRatio * 1000))";

/// Changes the three of `NEW_SETTINGS_JS`, as the user does.
const FLIP_NEW_SETTINGS_JS: &str = "(() => { const z = document.getElementById('s-zoom'); \
    z.value = z.value === '100' ? '150' : '100'; z.dispatchEvent(new Event('change')); \
    document.getElementById('s-closeask').click(); document.getElementById('s-askdownload').click(); })()";

fn newest_overlay(app: &App) -> Option<&wry::WebView> {
    app.wins.get(newest_window(app)).and_then(|w| w.overlay.view())
}

fn newest_overlay_js(app: &App, js: &str) {
    match newest_overlay(app) {
        Some(v) => {
            let _ = v.evaluate_script(js);
        }
        None => check("second-window-overlay-exists", false, "no overlay webview"),
    }
}

/// Clicks the close button of the newest window's strip.
fn close_newest_window(app: &App) {
    match strip_of(app, newest_window(app)) {
        Some(v) => {
            let _ = v.evaluate_script("document.getElementById('close').click()");
        }
        None => check("second-window-strip-exists", false, "no strip"),
    }
}

/// Where the save-question steps put their files.
fn save_folder() -> PathBuf {
    dir().join("dl-ask")
}

/// The gates of the close-zoom-save suite.
fn close_zoom_save_gate(n: u32) -> Option<Gate> {
    let drawn = Script {
        view: newest_overlay,
        js: || CLOSE_ASK_JS.to_string(),
        ok: |r| field(r, "shown") == "true" && field(r, "focus") == "ca-no",
    };
    let two_windows = Gate::app(|app| app.wins.len() == 2 && window_ready(app, newest_window(app)) && answered());
    let one_window = Gate::app(|app| app.wins.len() == 1 && answered());
    let question = Gate::app(|app| overlay_of(app, newest_window(app), Mode::CloseAsk) && answered()).and(drawn);
    let question_gone =
        Gate::app(|app| app.wins.get(newest_window(app)).is_some_and(|w| w.overlay.mode == Mode::Hidden) && answered());
    Some(match n {
        574 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        575 => Gate::app(|app| loaded(app, "https://example.org/?default-zoom")),
        576 => Gate::app(settings_shows).and(in_settings(|| SETTINGS_DRAWN_JS.to_string(), |r| r == "true")),
        577 => Gate::app(|app| {
            let s = &app.settings.value;
            s.default_zoom.percent() == 150 && !s.confirm_close && s.ask_download
        }),
        578 => Gate::app(|app| {
            let s = &app.settings.value;
            s.default_zoom.percent() == 100 && s.confirm_close && !s.ask_download
        }),
        579 => Gate::app(|app| loaded(app, "https://example.com/?fresh")),
        580 => Gate::app(|app| loaded(app, "https://example.org/?other") && answered()),
        581 => Gate::app(|app| tab_zoom(app) == 175 && answered())
            .and(in_ui(|| STRIP_ZOOM_JS.to_string(), |r| r != "hidden")),
        582 => Gate::app(|app| tab_zoom(app) == 150 && answered())
            .and(in_ui(|| STRIP_ZOOM_JS.to_string(), |r| r == "hidden")),
        583 => Gate::app(|app| tab_zoom(app) == 125 && answered()),
        584 | 588 => Gate::app(|_| answered()),
        585 => Gate::app(|app| suspended(app, "cz-fresh") && answered()),
        587 => Gate::app(|app| awake(app, "cz-fresh") && answered()),
        589 | 596 | 598 => two_windows,
        590 | 592 | 594 => question,
        591 | 593 => question_gone,
        595 | 597 | 599 => one_window,
        600 => Gate::app(|app| overlay_shows(app, Mode::CloseAsk) && answered()).and(in_overlay(
            || CLOSE_ASK_JS.to_string(),
            |r| field(r, "shown") == "true" && field(r, "focus") == "ca-no",
        )),
        601 => Gate::app(|app| overlay_closed(app) && answered()),
        602 => Gate::app(|app| app.downloads.asks.open().is_some() && answered()),
        603 => Gate::app(|app| app.downloads.asks.open().is_none() && answered()),
        604 => Gate::app(|app| app.downloads.asks.open().is_some() && answered()),
        605 => Gate::app(|app| app.downloads.asks.open().is_some() && app.downloads.asks.waiting() == 1),
        // Saved, with its mark written, and the second download's dialog due.
        606 => Gate::app(|app| {
            let zone = save_folder().join("picked.txt:Zone.Identifier");
            i64::from(app.downloads.completed) > recall("cz-completed")
                && std::fs::metadata(zone).is_ok()
                && app.downloads.asks.open().is_some_and(|q| q.tab as i64 != recall("cz-dl-tab"))
        }),
        607 => Gate::app(|app| app.downloads.parked() == 0 && app.downloads.asks.open().is_none() && answered()),
        _ => return None,
    })
}

fn tab_sleep_step(app: &mut App, n: u32) {
    use crate::settings::{SettingsCmd, Sleep};
    app.wins.select(WinId::FIRST);
    let tab = |key| recall(key) as TabId;
    let active = |app: &App| app.win().tabs.active();
    let open = |app: &mut App, url: &str, activate: bool| app.open_tab(url, crate::tabs::Placement::End, activate).ok();
    match n {
        549 => {
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(SLEEPER_URL.into())));
        }
        550 => {
            remember("ts-a", active(app).map_or(-1, i64::from));
            remember("ts-ask", open(app, ASKER_URL, true).map_or(-1, i64::from));
        }
        551 => page_js(app, "navigator.geolocation.getCurrentPosition(() => {}, () => {});"),
        552 => {
            crate::settings::open(app, None);
            remember("ts-settings", active(app).map_or(-1, i64::from));
        }
        553 => {
            settings_click(app, "input[name=s-sleep][value=\"5m\"]");
            settings_click(app, "#s-recent");
        }
        554 => {
            check(
                "settings-page-sets-the-sleeping-time-and-recent-switching",
                app.settings.value.sleep_tabs == Sleep::Minutes5 && app.settings.value.ctrl_tab_recent,
                format!("{:?}; recent {}", app.settings.value.sleep_tabs, app.settings.value.ctrl_tab_recent),
            );
            remember("ts-slow", open(app, SLOW_URL, false).map_or(-1, i64::from));
            remember("ts-used", open(app, IN_USE_URL, true).map_or(-1, i64::from));
        }
        555 => app.sleep_after_override = Some(SHORT_SLEEP),
        556 => {
            let rest = |app: &App, key| app.win().tabs.get(tab(key)).map(|t| t.rest);
            check(
                "an-unused-tab-is-suspended",
                rest(app, "ts-a") == Some(Rest::Asleep) && suspended(app, "ts-a"),
                format!("{:?}", rest(app, "ts-a")),
            );
            let slow = app.win().tabs.get(tab("ts-slow")).is_some_and(|t| t.loading);
            check(
                "tabs-in-use-are-not-suspended",
                slow && awake(app, "ts-slow")
                    && active(app) == Some(tab("ts-used"))
                    && awake(app, "ts-used")
                    && awake(app, "ts-settings"),
                format!(
                    "loading {slow}; {:?} {:?} {:?}",
                    rest(app, "ts-slow"),
                    rest(app, "ts-used"),
                    rest(app, "ts-settings")
                ),
            );
            check(
                "a-tab-that-asked-for-a-permission-stays-awake",
                awake(app, "ts-ask"),
                format!("{:?}; suspended {}", rest(app, "ts-ask"), suspended(app, "ts-ask")),
            );
            // Not again until the next step has marked the page.
            app.sleep_after_override = None;
            if let Some(v) = app.view(tab("ts-a")) {
                let _ = v.load_url(SLEEPER_MOVED_URL);
            }
        }
        557 => {
            let url = app.win().tabs.get(tab("ts-a")).map(|t| t.url.clone()).unwrap_or_default();
            check("a-sleeping-tab-can-be-navigated", url == SLEEPER_MOVED_URL, &url);
            if let Some(v) = app.view(tab("ts-a")) {
                let _ = v.evaluate_script("window.__kept = 'yes';");
            }
            app.sleep_after_override = Some(SHORT_SLEEP);
        }
        558 => app.activate(tab("ts-a")),
        559 => {
            let woken = awake(app, "ts-a");
            eval(
                app.view(tab("ts-a")),
                "a-woken-tab-keeps-its-state-and-runs-script",
                "String(window.__kept)",
                move |r| {
                    check(
                        "a-woken-tab-keeps-its-state-and-runs-script",
                        woken && r == "yes",
                        format!("awake {woken}; {r}"),
                    );
                },
            );
            app.activate(tab("ts-used"));
        }
        560 => {
            // The settings tab is in front, so a profile-wide call goes
            // through the web page that is left, which sleeps.
            app.activate(tab("ts-settings"));
            let through_sleeper = app.content_view().is_some_and(crate::native::is_suspended);
            remember("ts-through", i64::from(through_sleeper));
            app.win_mut().overlay.cleared = None;
            app.handle(UserEvent::SettingsPage(tab("ts-settings"), SettingsCmd::ClearData));
        }
        561 => {
            check(
                "profile-calls-work-through-a-sleeping-tab",
                recall("ts-through") == 1 && app.win().overlay.cleared == Some(true),
                format!("asleep {}; {:?}", recall("ts-through"), app.win().overlay.cleared),
            );
            app.handle(UserEvent::SettingsPage(tab("ts-settings"), SettingsCmd::SleepTabs(Sleep::Off)));
        }
        562 => {
            check(
                "turning-sleeping-off-wakes-the-tabs",
                awake(app, "ts-a") && app.sleep_due.is_none(),
                format!("due {:?}", app.sleep_due),
            );
            app.sleep_after_override = None;
            let settings = tab("ts-settings");
            app.handle(UserEvent::SettingsPage(settings, SettingsCmd::SleepTabs(Sleep::default())));
            app.close_tab(tab("ts-ask"), false);
            app.close_tab(tab("ts-slow"), false);
            // Used last to first: the tab in use, the settings, the first.
            let (a, used) = (tab("ts-a"), tab("ts-used"));
            for id in [a, settings, used] {
                app.activate(id);
            }
            app.ctrl = Some(true);
            press(app, vk::TAB, CTRL);
            let first = active(app);
            press(app, vk::TAB, CTRL);
            let second = active(app);
            check(
                "ctrl-tab-walks-back-through-the-tabs-used",
                first == Some(settings) && second == Some(a),
                format!("{first:?} {second:?} want {settings} {a}"),
            );
            press(app, vk::TAB, CTRL_SHIFT);
            let back = active(app);
            check("ctrl-shift-tab-walks-the-other-way", back == Some(settings), format!("{back:?}"));
            press(app, vk::TAB, CTRL);
            app.ctrl = Some(false);
        }
        563 => {
            check(
                "releasing-ctrl-ends-the-walk",
                !app.win().tabs.walking() && active(app) == Some(tab("ts-a")),
                format!("{:?}", active(app)),
            );
            app.ctrl = Some(true);
            press(app, vk::TAB, CTRL);
            let previous = active(app);
            check(
                "the-tab-reached-becomes-the-newest",
                previous == Some(tab("ts-used")),
                format!("{previous:?} want {}", tab("ts-used")),
            );
            app.ctrl = Some(false);
        }
        564 => {
            let (a, settings, used) = (tab("ts-a"), tab("ts-settings"), tab("ts-used"));
            app.activate(a);
            press(app, vk::NEXT, CTRL);
            let next = active(app);
            check("ctrl-page-down-keeps-the-strip-order", next == Some(settings), format!("{next:?}"));
            app.ctrl = None;
            app.handle(UserEvent::SettingsPage(settings, SettingsCmd::CtrlTabRecent(false)));
            // Along the strip this is the tab in use; the tab used last before
            // the settings is the first.
            press(app, vk::TAB, CTRL);
            let after = active(app);
            check(
                "ctrl-tab-follows-the-strip-when-the-setting-is-off",
                after == Some(used),
                format!("{after:?} want {used}, not {a}"),
            );
            close_settings(app);
        }
        565 => {
            // Both web tabs are left unused behind the settings.
            crate::settings::open(app, None);
            remember("ts-settings", active(app).map_or(-1, i64::from));
            app.sleep_after_override = Some(SHORT_SLEEP);
        }
        566 => {
            let (https, gpc) = (app.settings.value.https_only, app.settings.value.gpc);
            remember("ts-https", i64::from(https));
            remember("ts-gpc", i64::from(gpc));
            let settings = tab("ts-settings");
            app.handle(UserEvent::SettingsPage(settings, SettingsCmd::HttpsOnly(!https)));
            check(
                "a-privacy-switch-that-changes-no-page-leaves-tabs-asleep",
                asleep(app, "ts-a") && asleep(app, "ts-used"),
                format!("suspended {} {}", suspended(app, "ts-a"), suspended(app, "ts-used")),
            );
            app.handle(UserEvent::SettingsPage(settings, SettingsCmd::Gpc(!gpc)));
            check(
                "a-tab-woken-by-a-privacy-switch-is-marked-awake",
                awake(app, "ts-a") && awake(app, "ts-used"),
                format!("suspended {} {}", suspended(app, "ts-a"), suspended(app, "ts-used")),
            );
        }
        567 => {
            check(
                "a-woken-tab-goes-back-to-sleep",
                asleep(app, "ts-a") && asleep(app, "ts-used"),
                format!("suspended {} {}", suspended(app, "ts-a"), suspended(app, "ts-used")),
            );
            app.sleep_after_override = None;
            let settings = tab("ts-settings");
            let (https, gpc) = (recall("ts-https") == 1, recall("ts-gpc") == 1);
            app.handle(UserEvent::SettingsPage(settings, SettingsCmd::HttpsOnly(https)));
            app.handle(UserEvent::SettingsPage(settings, SettingsCmd::Gpc(gpc)));
            set_notifications(app, "ts-used", crate::site_info::ALLOW, 1);
        }
        568 => {
            app.kept_to_notify = None;
            app.sleep_after_override = Some(SHORT_SLEEP);
        }
        569 => {
            let rest = app.win().tabs.get(tab("ts-used")).map(|t| t.rest);
            check(
                "a-tab-of-a-site-that-may-notify-stays-awake",
                asleep(app, "ts-a") && !suspended(app, "ts-used") && rest != Some(Rest::Asleep),
                format!("{rest:?}; suspended {}", suspended(app, "ts-used")),
            );
            set_notifications(app, "ts-used", crate::site_info::DEFAULT, 2);
        }
        570 => {
            check(
                "taking-the-permission-back-lets-the-tab-sleep",
                asleep(app, "ts-used"),
                format!("suspended {}", suspended(app, "ts-used")),
            );
            app.foreground = Some(true);
            remember("ts-second", open(app, SECOND_URL, true).map_or(-1, i64::from));
        }
        571 => app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Site(SiteCmd::Open(120)))),
        572 => {
            // The woken tab stays awake whatever the check finds.
            app.sleep_after_override = None;
            overlay_js(app, "document.querySelector('#si-perms input[name=\"si-k-4\"][value=\"1\"]').click()");
        }
        573 => {
            let rest = app.win().tabs.get(tab("ts-used")).map(|t| t.rest);
            check(
                "allowing-notifications-wakes-the-sites-sleeping-tabs",
                !suspended(app, "ts-used") && rest != Some(Rest::Asleep) && suspended(app, "ts-a"),
                format!("{rest:?}; other site suspended {}", suspended(app, "ts-a")),
            );
            set_notifications(app, "ts-used", crate::site_info::DEFAULT, 3);
            crate::overlay::close(app);
            app.foreground = None;
            // Two tabs for the finale, which closes them.
            app.close_tab(tab("ts-second"), false);
            close_settings(app);
        }
        _ => {}
    }
}

fn close_zoom_save_step(app: &mut App, n: u32) {
    use crate::downloads::SaveEvent;
    use crate::settings::{SettingsCmd, Startup};
    app.wins.select(WinId::FIRST);
    let second = newest_window(app);
    match n {
        574 => {
            // Taser counts as in front whoever uses the desktop: a focus loss
            // would close the question.
            app.foreground = Some(true);
            crate::overlay::close(app);
            close_extra_tabs(app);
            let url = "https://example.org/?default-zoom".to_string();
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(url)));
        }
        575 => crate::settings::open(app, None),
        576 => {
            settings_eval(app, "new-settings-show-their-defaults", NEW_SETTINGS_JS, |r| {
                check("new-settings-show-their-defaults", r == "zoom=100;closeask=true;ask=false", &r);
            });
            settings_js(app, FLIP_NEW_SETTINGS_JS);
        }
        577 => {
            let s = &app.settings.value;
            check(
                "new-settings-reach-rust",
                s.default_zoom.percent() == 150 && !s.confirm_close && s.ask_download,
                format!("{} {} {}", s.default_zoom.percent(), s.confirm_close, s.ask_download),
            );
            settings_js(app, FLIP_NEW_SETTINGS_JS);
        }
        578 => {
            close_settings(app);
            if let Some(id) = app.win().tabs.active() {
                remember("cz-first", i64::from(id));
            }
            if let Some(zoom) = crate::page_tools::DefaultZoom::from_percent(150) {
                settings_cmd(app, SettingsCmd::Zoom(zoom));
            }
            check("default-zoom-applies-to-an-open-tab", zoomed(app, "cz-first", 150), app.win().tabs.to_json());
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
            let url = "https://example.com/?fresh".to_string();
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(url)));
        }
        579 => {
            if let Some(id) = app.win().tabs.active() {
                remember("cz-fresh", i64::from(id));
            }
            check("default-zoom-reaches-a-new-tab", zoomed(app, "cz-fresh", 150), app.win().tabs.to_json());
            let url = "https://example.org/?other".to_string();
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(url)));
        }
        580 => {
            check("default-zoom-holds-across-sites", zoomed(app, "cz-fresh", 150), app.win().tabs.to_json());
            ui_eval(app, "strip-shows-no-zoom-at-the-default", STRIP_ZOOM_JS, |r| {
                check("strip-shows-no-zoom-at-the-default", r == "hidden", &r);
            });
            app.handle(UserEvent::Shortcut(here(app), Shortcut::Page(PageKey::ZoomIn)));
        }
        581 => {
            ui_eval(app, "zoom-away-from-the-default-shows-in-the-strip", STRIP_ZOOM_JS, |r| {
                check("zoom-away-from-the-default-shows-in-the-strip", r.contains("175"), &r);
            });
            press(app, u32::from(b'0'), CTRL);
        }
        582 => {
            check("zoom-reset-goes-to-the-default", zoomed(app, "cz-fresh", 150), app.win().tabs.to_json());
            crate::settings::open(app, None);
            let zoom = settings_view(app).and_then(crate::native::zoom_factor);
            check(
                "settings-page-stays-at-100-percent",
                zoom.is_some_and(|z| (z - 1.0).abs() < 0.001),
                format!("{zoom:?}"),
            );
            close_settings(app);
            app.activate(recall("cz-first") as TabId);
            app.handle(UserEvent::Shortcut(here(app), Shortcut::Page(PageKey::ZoomOut)));
        }
        583 => {
            if let Some(zoom) = crate::page_tools::DefaultZoom::from_percent(100) {
                settings_cmd(app, SettingsCmd::Zoom(zoom));
            }
            check(
                "default-zoom-change-keeps-a-tabs-own-zoom",
                zoomed(app, "cz-first", 125) && zoomed(app, "cz-fresh", 100),
                app.win().tabs.to_json(),
            );
            // 67 % is the step two thirds, on a new tab too.
            if let Some(zoom) = crate::page_tools::DefaultZoom::from_percent(67) {
                settings_cmd(app, SettingsCmd::Zoom(zoom));
                app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
                let factor = app.win().tabs.active().map_or(0.0, |id| native_zoom(app, id));
                check("default-zoom-67-is-the-exact-step", (factor - 2.0 / 3.0).abs() < 0.0005, factor);
                settings_cmd(app, SettingsCmd::Zoom(crate::page_tools::DefaultZoom::default()));
            }
        }
        // A tab left behind, asleep, takes a changed default too.
        584 => {
            let view = app.view(recall("cz-fresh") as TabId);
            eval(view, "cz-pixel-ratio-before-sleeping", PIXEL_RATIO_JS, |r| {
                remember("cz-ratio", r.parse().unwrap_or(-1));
            });
            crate::settings::open(app, None);
            app.sleep_after_override = Some(SHORT_SLEEP);
        }
        585 => {
            app.sleep_after_override = None;
            let zoom = crate::page_tools::DefaultZoom::from_percent(150);
            if let (Some(zoom), Some(tab)) = (zoom, app.win().tabs.settings_tab()) {
                app.handle(UserEvent::SettingsPage(tab, SettingsCmd::Zoom(zoom)));
            }
        }
        586 => {
            let id = recall("cz-fresh") as TabId;
            let rest = app.win().tabs.get(id).map(|t| t.rest);
            check(
                "a-sleeping-tab-takes-the-new-default-zoom",
                zoomed(app, "cz-fresh", 150) && !suspended(app, "cz-fresh") && rest != Some(Rest::Asleep),
                format!("{rest:?}; suspended {}; zoom {}", suspended(app, "cz-fresh"), native_zoom(app, id)),
            );
            app.activate(id);
        }
        587 => {
            let before = recall("cz-ratio");
            let view = app.view(recall("cz-fresh") as TabId);
            eval(view, "a-woken-tab-shows-the-new-default-zoom", PIXEL_RATIO_JS, move |r| {
                let now: i64 = r.parse().unwrap_or(-1);
                // 100 % before it slept, 150 % now.
                check(
                    "a-woken-tab-shows-the-new-default-zoom",
                    before > 0 && (now * 2 - before * 3).abs() <= 6,
                    format!("{before} then {now}"),
                );
            });
        }
        588 => {
            settings_cmd(app, SettingsCmd::Zoom(crate::page_tools::DefaultZoom::default()));
            close_extra_tabs(app);
            press(app, vk::N, CTRL);
        }
        589 | 596 => {
            app.handle(UserEvent::Ui(second, UiCommand::NewTab));
            close_newest_window(app);
        }
        590 => {
            // Taser is in front, so the window was not asked forward.
            let state =
                app.wins.len() == 2 && tab_count(app, second) == 2 && !app.quit && app.brought_forward.is_none();
            eval(newest_overlay(app), "close-button-asks-before-several-tabs", CLOSE_ASK_JS, move |r| {
                let t = crate::i18n::t;
                check(
                    "close-button-asks-before-several-tabs",
                    state
                        && field(&r, "title") == t("close-ask.window.title")
                        && field(&r, "body") == crate::i18n::plural("close-ask.window.body", 2, &[])
                        && field(&r, "never") == "false",
                    &r,
                );
            });
            newest_overlay_js(app, &key_js("Escape"));
        }
        591 => {
            check(
                "close-question-escape-keeps-the-window",
                app.wins.len() == 2 && tab_count(app, second) == 2 && app.settings.value.confirm_close,
                format!("{} windows, {} tabs", app.wins.len(), tab_count(app, second)),
            );
            // Closed while Taser is behind other programs (the taskbar).
            app.foreground = Some(false);
            close_newest_window(app);
        }
        592 => {
            app.foreground = Some(true);
            check(
                "close-question-brings-its-window-forward",
                app.brought_forward == Some(second),
                format!("{:?}", app.brought_forward),
            );
            newest_overlay_js(
                app,
                "document.getElementById('ca-never').click(); document.getElementById('ca-no').click()",
            );
        }
        593 => {
            check(
                "close-question-cancel-never-changes-nothing",
                app.wins.len() == 2 && app.settings.value.confirm_close,
                format!("{} windows, asks {}", app.wins.len(), app.settings.value.confirm_close),
            );
            close_newest_window(app);
        }
        594 => newest_overlay_js(
            app,
            "document.getElementById('ca-never').click(); document.getElementById('ca-yes').click()",
        ),
        595 => {
            check(
                "close-question-yes-closes-and-stops-asking",
                app.wins.len() == 1 && !app.settings.value.confirm_close && !app.quit,
                format!("{} windows, asks {}", app.wins.len(), app.settings.value.confirm_close),
            );
            press(app, vk::N, CTRL);
        }
        597 => {
            check(
                "no-question-once-turned-off",
                app.wins.len() == 1 && overlay_closed(app),
                format!("{} windows, mode {:?}", app.wins.len(), app.win().overlay.mode),
            );
            settings_cmd(app, SettingsCmd::ConfirmClose(true));
            press(app, vk::N, CTRL);
        }
        598 => close_newest_window(app),
        599 => {
            check(
                "one-tab-window-closes-without-a-question",
                app.wins.len() == 1 && overlay_closed(app) && app.settings.value.confirm_close,
                format!("{} windows, mode {:?}", app.wins.len(), app.win().overlay.mode),
            );
            // Quitting loses the tabs only if the next start opens none.
            settings_cmd(app, SettingsCmd::Startup(Startup::Blank));
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
            press(app, vk::Q, CTRL_SHIFT);
        }
        600 => {
            let state = !app.quit && app.win().tabs.len() == 2;
            overlay_eval(app, "quit-asks-when-tabs-would-be-lost", CLOSE_ASK_JS, move |r| {
                check(
                    "quit-asks-when-tabs-would-be-lost",
                    state && field(&r, "title") == crate::i18n::t("close-ask.quit.title"),
                    &r,
                );
            });
            overlay_click(app, "#ca-no");
        }
        601 => {
            check("quit-cancelled-keeps-running", !app.quit && app.win().tabs.len() == 2, app.win().tabs.len());
            settings_cmd(app, SettingsCmd::Startup(Startup::Last));
            settings_cmd(app, SettingsCmd::AskDownload(true));
            close_extra_tabs(app);
            // Into an empty folder of the self-test's own.
            let folder = save_folder();
            let _ = std::fs::remove_dir_all(&folder);
            let _ = std::fs::create_dir_all(&folder);
            if let Some(view) = app.content_view() {
                crate::native::set_download_folder(view, &folder.to_string_lossy());
            }
            // A port of 0 (no server) fails the next step's check.
            remember("cz-port", serve_attachment().map_or(0, i64::from));
            navigate_to_attachment(app);
            remember("cz-started", i64::from(app.downloads.started));
            remember("cz-failed", i64::from(app.downloads.failed));
            remember("cz-completed", i64::from(app.downloads.completed));
        }
        602 => {
            let folder = save_folder();
            let q = app.downloads.asks.open().cloned();
            check(
                "download-waits-for-the-save-question",
                q.as_ref().is_some_and(|q| {
                    q.dir == folder && q.name == "xb-test.txt" && app.win().tabs.active().map(u64::from) == Some(q.tab)
                }) && i64::from(app.downloads.started) == recall("cz-started")
                    && !folder.join("xb-test.txt").exists(),
                format!("{q:?}; started {}", app.downloads.started),
            );
            // What `sleep::in_use` asks: the tab does not sleep meanwhile.
            check(
                "a-save-question-keeps-its-tab-awake",
                q.as_ref().is_some_and(|q| crate::downloads::keeps_view(app, q.tab as TabId)),
                format!("{q:?}"),
            );
            if let Some(q) = q {
                app.handle(UserEvent::SaveAs(SaveEvent::Chosen { id: q.id, path: None }));
            }
        }
        603 => {
            let files = std::fs::read_dir(save_folder()).map_or(usize::MAX, |d| d.count());
            let d = &app.downloads;
            check(
                "download-save-cancelled-saves-nothing",
                files == 0
                    && i64::from(d.started) == recall("cz-started")
                    && i64::from(d.failed) == recall("cz-failed")
                    && d.parked() == 0,
                format!("{files} files; {d:?}"),
            );
            navigate_to_attachment(app);
        }
        604 => {
            if let Some(id) = app.win().tabs.active() {
                remember("cz-dl-tab", i64::from(id));
            }
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
            navigate_to_attachment(app);
        }
        605 => {
            let tab = recall("cz-dl-tab") as TabId;
            let q = app.downloads.asks.open().cloned();
            check(
                "download-questions-come-one-at-a-time",
                q.as_ref().is_some_and(|q| q.tab == u64::from(tab)) && app.downloads.asks.waiting() == 1,
                format!("{q:?}; {} waiting", app.downloads.asks.waiting()),
            );
            app.close_tab(tab, true);
            check(
                "download-question-survives-its-closed-tab",
                app.downloads.parked() == 1 && app.downloads.asks.open() == q.as_ref(),
                format!("{} parked; {:?}", app.downloads.parked(), app.downloads.asks.open()),
            );
            if let Some(q) = q {
                let path = Some(save_folder().join("picked.txt"));
                app.handle(UserEvent::SaveAs(SaveEvent::Chosen { id: q.id, path }));
            }
        }
        606 => {
            let file = save_folder().join("picked.txt");
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            check("download-saves-where-it-was-chosen", text == DOWNLOAD_BODY, &text);
            let zone = std::fs::read_to_string(save_folder().join("picked.txt:Zone.Identifier")).unwrap_or_default();
            check("chosen-download-carries-the-mark-of-the-web", zone.contains("ZoneId=3"), &zone);
            let q = app.downloads.asks.open().cloned();
            check(
                "next-save-question-follows",
                q.as_ref().is_some_and(|q| app.win().tabs.active().map(u64::from) == Some(q.tab)),
                format!("{q:?}"),
            );
            if let Some(q) = q {
                app.handle(UserEvent::SaveAs(SaveEvent::Chosen { id: q.id, path: None }));
            }
            settings_cmd(app, SettingsCmd::AskDownload(false));
        }
        607 => {
            check("closed-tabs-view-is-let-go-after-saving", app.downloads.parked() == 0, app.downloads.parked());
            // Two tabs for the finale, which closes them.
            close_extra_tabs(app);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
            app.foreground = None;
        }
        _ => {}
    }
}

fn navigate_to_attachment(app: &mut App) {
    let url = format!("http://127.0.0.1:{}/xb-test.txt", recall("cz-port"));
    app.handle(UserEvent::Ui(app.win_id(), UiCommand::Navigate(url)));
}

// ---- Picture in picture and screenshots (suite `pip-screenshot`) ----

/// A canvas's stream in every `video` of the page, playing but for `#b`; the
/// page then takes `requestPictureInPicture` away from its own scripts.
const VIDEO_PAGE_SCRIPT: &str = "<script>const c=document.createElement('canvas');c.width=320;c.height=180;\
const g=c.getContext('2d');let i=0;const d=()=>{g.fillStyle=i++%2?'#357':'#753';g.fillRect(0,0,320,180)};d();\
setInterval(d,100);const s=c.captureStream();for(const v of document.querySelectorAll('video')){v.muted=true;\
v.srcObject=s;v.play().then(()=>{if(v.id==='b')v.pause()})}\
HTMLVideoElement.prototype.requestPictureInPicture=()=>Promise.reject(new Error('page'));</script>";

/// `true` once the videos of a video page have frames: `#a` playing, `#b`
/// (where there is one) paused.
const VIDEOS_READY_JS: &str = "(() => { const a = document.getElementById('a'), b = document.getElementById('b'); \
  return !!a && a.videoWidth > 0 && !a.paused && (!b || (b.videoWidth > 0 && b.paused)); })()";

/// The id of the video in picture in picture, or `none`.
const PIP_JS: &str = "document.pictureInPictureElement ? document.pictureInPictureElement.id : 'none'";

/// The message line's text, empty while it is down.
const MESSAGE_JS: &str = "(() => { const n = document.getElementById('fs-notice'); \
  return n.hidden ? '' : document.getElementById('fs-notice-text').textContent; })()";

/// Where the strip's page draws the message line, and whether the strip is
/// still usable.
const MESSAGE_LINE_JS: &str = "(() => { const n = document.getElementById('fs-notice'), r = n.getBoundingClientRect(); \
  return `bar=${n.hasAttribute('data-bar')};top=${r.top};bottom=${r.bottom};height=${innerHeight};\
inert=${document.getElementById('strip').inert}`; })()";

/// The first screenshot's path and bytes, for the step after the second.
static FIRST_SHOT: std::sync::Mutex<Option<(PathBuf, Vec<u8>)>> = std::sync::Mutex::new(None);

/// Video pages: two videos, one that asks not to be taken, and one in a frame
/// the page's own documents do not include. Returns the port.
fn serve_video_pages() -> Option<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    serve_each(listener, |mut stream| {
        use std::io::Read;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let mut buf = [0u8; 2048];
        let n = stream.read(&mut buf).unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let body = match request.split(' ').nth(1) {
            Some("/off") => format!("<video id=a disablepictureinpicture></video>{VIDEO_PAGE_SCRIPT}"),
            Some("/framed") => "<iframe sandbox width=400 height=300 srcdoc=\"<video></video>\"></iframe>".to_string(),
            _ => format!(
                "<video id=a style=\"width:240px;height:135px\"></video>\
                 <video id=b style=\"width:480px;height:270px\"></video>{VIDEO_PAGE_SCRIPT}"
            ),
        };
        let body = format!("<!doctype html><title>Video</title>{body}");
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
    });
    Some(port)
}

/// The download folder of the suite's screenshots.
fn shot_dir() -> PathBuf {
    dir().join("screenshots")
}

/// The files in `shot_dir`, by name.
fn shots() -> Vec<PathBuf> {
    let entries = std::fs::read_dir(shot_dir()).into_iter().flatten().flatten();
    let mut found: Vec<PathBuf> = entries.map(|e| e.path()).collect();
    found.sort();
    found
}

/// The file's bytes, if it is a PNG written to its end.
fn whole_png(path: &std::path::Path) -> Option<Vec<u8>> {
    let png = std::fs::read(path).ok()?;
    (png.starts_with(b"\x89PNG\r\n\x1a\n") && png.ends_with(b"IEND\xae\x42\x60\x82")).then_some(png)
}

/// What the window says about the screenshot saved as `path`.
fn saved_text(path: &std::path::Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let folder = path.parent().unwrap_or(path).to_string_lossy();
    crate::i18n::tf("screenshot.saved", &[("name", &name), ("folder", &folder)])
}

/// The message line in a normal window: the UI webview one line taller than
/// the strip, and the topmost of the window's children over that line.
fn line_on_top(app: &App) -> (bool, String) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::UI::WindowsAndMessaging::{CWP_SKIPINVISIBLE, ChildWindowFromPointEx};
    let (_, y, w, h) = bounds_of(app, &app.win().ui);
    let want = crate::app::UI_HEIGHT + crate::app::MESSAGE_HEIGHT;
    let scale = app.win().window.scale_factor();
    let line = crate::app::UI_HEIGHT + crate::app::MESSAGE_HEIGHT / 2.0;
    let mut host = HWND::default();
    let pt = POINT { x: (w / 2.0 * scale) as i32, y: (line * scale) as i32 };
    // SAFETY: the self-test's own window and webview, on the UI thread;
    // `host` is a local out parameter.
    let hit = unsafe {
        let _ = app.win().ui.controller().ParentWindow(&mut host);
        ChildWindowFromPointEx(HWND(app.win().window.hwnd() as _), pt, CWP_SKIPINVISIBLE)
    };
    let ok = y.abs() <= 1.0 && (h - want).abs() <= 1.0 && !host.is_invalid() && hit == host;
    (ok, format!("ui at {y}, {w}x{h}, child at the line {:?}, ui host {:?}", hit.0, host.0))
}

fn navigate(app: &mut App, url: String) {
    app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(url)));
}

/// The gates of the pip-screenshot suite.
fn pip_gate(n: u32) -> Option<Gate> {
    fn videos() -> Script {
        in_page(|| VIDEOS_READY_JS.to_string(), |r| r == "true")
    }
    fn message(ok: fn(&str) -> bool) -> Gate {
        Gate::app(|app| app.win().fullscreen.notice_up()).and(in_ui(|| MESSAGE_JS.to_string(), ok))
    }
    Some(match n {
        // Its own start: one tab with a page, nothing asked, the window restored.
        608 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        609 => Gate::app(|app| loaded(app, "http://127.0.0.1:")).and(videos()),
        // The shortcut (step 609) put the playing video out.
        610 => Gate::script(in_page(|| PIP_JS.to_string(), |r| r == "a")),
        611 | 619 => Gate::app(|app| overlay_shows(app, Mode::Menu) && answered()),
        // The menu item (step 611) took it back.
        612 => Gate::script(in_page(|| PIP_JS.to_string(), |r| r == "none")),
        613 => Gate::app(|app| active_url(app).ends_with("/off") && idle(app)).and(videos()),
        614 => message(|r| r == crate::i18n::t("pip.disabled")),
        615 => Gate::app(|app| active_url(app).ends_with("/framed") && idle(app)),
        616 => message(|r| r == crate::i18n::t("pip.framed")),
        617 => Gate::app(|app| loaded(app, "https://example.net/")),
        618 => message(|r| r == crate::i18n::t("pip.no-video")),
        620 => message(|r| shots().first().is_some_and(|p| r == saved_text(p))),
        621 => Gate::app(|_| shots().len() == 2 && shots().iter().all(|p| whole_png(p).is_some())),
        622 => Gate::app(settings_shows),
        623 => message(|r| r == crate::i18n::t("screenshot.not-a-page")),
        // The line's time is over.
        624 => Gate::app(|app| !app.win().fullscreen.notice_up() && answered()),
        625 => Gate::app(|app| loaded(app, "http://127.0.0.1:")).and(videos()),
        626 => Gate::script(in_page(|| PIP_JS.to_string(), |r| r == "a")),
        // The window was looked for, and found, when the tab came due.
        627 => Gate::app(|app| app.kept_floating == Some(recall("pip-tab") as TabId)),
        628 => Gate::app(|app| asleep(app, "pip-tab")),
        629 => Gate::app(|app| loaded(app, "https://example.net/")),
        630 => Gate::app(|app| app.win().fullscreen.message_waiting()),
        631 => message(|r| r == crate::i18n::t("pip.no-video")),
        _ => return None,
    })
}

fn pip_step(app: &mut App, n: u32) {
    app.wins.select(WinId::FIRST);
    match n {
        608 => {
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            let _ = std::fs::remove_dir_all(shot_dir());
            let _ = std::fs::create_dir_all(shot_dir());
            app.settings.value.download_dir = shot_dir().to_string_lossy().into_owned();
            let port = serve_video_pages().unwrap_or(0);
            remember("pip-port", i64::from(port));
            navigate(app, format!("http://127.0.0.1:{port}/"));
        }
        609 => {
            press(app, vk::Y, CTRL_SHIFT);
        }
        610 => {
            // `#a` is the smaller one but it plays; `#b` waits.
            page_eval(app, "pip-shortcut-puts-the-video-in-picture-in-picture", PIP_JS, |r| {
                check("pip-shortcut-puts-the-video-in-picture-in-picture", r == "a", &r);
            });
            press(app, vk::F, ALT);
        }
        611 => overlay_click(app, "[data-item=pip]"),
        612 => {
            let quiet = !app.win().fullscreen.notice_up();
            page_eval(app, "pip-menu-item-takes-the-video-out", PIP_JS, move |r| {
                check("pip-menu-item-takes-the-video-out", r == "none" && quiet, format!("{r}; quiet {quiet}"));
            });
            navigate(app, format!("http://127.0.0.1:{}/off", recall("pip-port")));
        }
        613 | 615 | 617 => {
            press(app, vk::Y, CTRL_SHIFT);
        }
        614 => {
            page_eval(app, "pip-leaves-a-video-that-asks-not-to-be-taken", PIP_JS, |r| {
                check("pip-leaves-a-video-that-asks-not-to-be-taken", r == "none", &r);
            });
            let (on_top, info) = line_on_top(app);
            ui_eval(app, "message-line-is-under-a-strip-that-stays-usable", MESSAGE_LINE_JS, move |r| {
                check(
                    "message-line-is-under-a-strip-that-stays-usable",
                    on_top && r == "bar=true;top=76;bottom=108;height=108;inert=false",
                    format!("{r}; {info}"),
                );
            });
            navigate(app, format!("http://127.0.0.1:{}/framed", recall("pip-port")));
        }
        616 => {
            check("pip-says-the-video-is-in-a-frame-of-another-origin", app.win().fullscreen.notice_up(), "no message");
            navigate(app, "https://example.net/".into());
        }
        618 => {
            check("pip-says-there-is-no-video", app.win().fullscreen.notice_up(), "no message");
            press(app, vk::F, ALT);
        }
        619 => overlay_click(app, "[data-item=screenshot]"),
        620 => {
            let found = shots();
            let first = found.first().and_then(|p| Some((p.clone(), whole_png(p)?)));
            let named = found.first().and_then(|p| p.file_name()).is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with("Taser ") && n.ends_with(".png") && n.len() == "Taser 2026-01-02 03.04.05.png".len()
            });
            // The picture is of the page: as wide as its webview, in pixels.
            let wide = app
                .active_view()
                .and_then(|v| v.bounds().ok())
                .map(|b| b.size.to_physical::<u32>(app.win().window.scale_factor()).width);
            let taken = first.as_ref().and_then(|(_, png)| Some(u32::from_be_bytes(png.get(16..20)?.try_into().ok()?)));
            check(
                "screenshot-is-saved-as-a-png-in-the-download-folder",
                found.len() == 1 && named && taken.zip(wide).is_some_and(|(a, b)| a.abs_diff(b) <= 2),
                format!("{found:?}; {taken:?} px wide, page {wide:?}"),
            );
            // The gate compared the text: it has the file's name and folder.
            check("screenshot-message-says-the-name-and-folder", app.win().fullscreen.notice_up(), "no message");
            *FIRST_SHOT.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = first;
            press(app, vk::S, CTRL_SHIFT);
        }
        621 => {
            let first = FIRST_SHOT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
            let kept = first.is_some_and(|(path, png)| whole_png(&path) == Some(png));
            check(
                "screenshot-shortcut-adds-a-file-and-keeps-the-first",
                shots().len() == 2 && kept,
                format!("{:?}; first kept {kept}", shots()),
            );
            navigate(app, "taser://settings".into());
        }
        622 => {
            press(app, vk::S, CTRL_SHIFT);
        }
        623 => {
            check(
                "screenshot-of-a-page-of-tasers-own-is-refused",
                settings_shows(app) && app.win().fullscreen.notice_up() && shots().len() == 2,
                format!("{:?}", shots()),
            );
            app.handle(UserEvent::Shortcut(here(app), Shortcut::CloseTab));
        }
        624 => {
            let (_, _, _, h) = bounds_of(app, &app.win().ui);
            ui_eval(app, "message-line-goes-away-after-its-time", MESSAGE_JS, move |r| {
                check(
                    "message-line-goes-away-after-its-time",
                    r.is_empty() && (h - crate::app::UI_HEIGHT).abs() <= 1.0,
                    format!("{r}; ui {h} high"),
                );
            });
            app.settings.value.download_dir = String::new();
            navigate(app, format!("http://127.0.0.1:{}/", recall("pip-port")));
        }
        625 => {
            press(app, vk::Y, CTRL_SHIFT);
        }
        626 => {
            remember("pip-tab", app.win().tabs.active().map_or(-1, i64::from));
            // Two tabs, as the finale needs; this one is not a web page.
            app.handle(UserEvent::Ui(app.win_id(), UiCommand::NewTab));
            app.kept_floating = None;
            app.sleep_after_override = Some(SHORT_SLEEP);
        }
        627 => {
            check("a-tab-with-a-picture-in-picture-window-stays-awake", !suspended(app, "pip-tab"), "it was suspended");
            if let Some(v) = app.view(recall("pip-tab") as TabId) {
                let _ = v.evaluate_script("document.exitPictureInPicture()");
            }
        }
        628 => {
            check("a-tab-sleeps-once-that-window-is-closed", asleep(app, "pip-tab"), "it is awake");
            app.sleep_after_override = None;
            navigate(app, "https://example.net/".into());
        }
        629 => {
            // The answer of the look comes after the notice is up.
            press(app, crate::page_tools::keys::F11, NONE);
            press(app, vk::Y, CTRL_SHIFT);
        }
        630 => {
            let full = app.win().fullscreen.on();
            ui_eval(app, "a-message-waits-for-the-full-screen-notice", MESSAGE_JS, move |r| {
                check(
                    "a-message-waits-for-the-full-screen-notice",
                    full && !r.is_empty() && r != crate::i18n::t("pip.no-video"),
                    &r,
                );
            });
            press(app, crate::page_tools::keys::F11, NONE);
        }
        631 => {
            check(
                "the-waiting-message-follows-the-notice",
                !app.win().fullscreen.on() && !app.win().fullscreen.message_waiting(),
                "still full screen, or still waiting",
            );
        }
        _ => {}
    }
}

// ---- The reader view (suite `reader-view`): `src/reader.rs` ----

/// The test hosts' page with an article (`testhosts::ARTICLE`).
const READER_ARTICLE_URL: &str = "https://example.com/article";

/// The reader has drawn what it was sent: the article, or that there is none.
const READER_DRAWN_JS: &str = "(() => { const a = document.getElementById('r-article'), \
  n = document.getElementById('r-none'); return String(!!a && (!a.hidden || !n.hidden)); })()";

/// What the reader drew of `testhosts::ARTICLE`: its title and byline, how
/// many of each block, the links and the first one's address, `live` (elements
/// that would run or load something), `ran` (the page's `onerror` or
/// `javascript:` ran here), `markup` (markup written as text stayed text),
/// `leak` (words that must not reach the reader) and `dropped` (the text of
/// the links that are not links).
const READER_PAGE_JS: &str = r#"(() => {
  const g = (id) => document.getElementById(id), body = g('r-body'), all = g('r-article').textContent;
  const n = (s) => body.querySelectorAll(s).length;
  const a = body.querySelector('a');
  const banned = ['TAMPERED', 'HIDDEN', 'SCRIPT-TEXT', 'FRAME-TEXT', 'ALT-TEXT', 'NAV-LINK', 'SIDEBAR', 'FOOTER'];
  return [
    `title=${g('r-title').textContent}`, `by=${g('r-byline').textContent}`, `p=${n(':scope > p')}`,
    `h2=${n(':scope > h2')}`, `quote=${n('blockquote')}`, `li=${n('ul > li')}`, `pre=${n('pre > code')}`,
    `lines=${body.querySelector('pre > code')?.textContent === 'tide = 3\nwind = 7'}`,
    `em=${n('em')}`, `strong=${n('strong')}`, `lang=${g('r-article').lang}`, `focus=${document.activeElement.id}`,
    `links=${n('a')}`, `href=${a ? a.getAttribute('href') : ''}`,
    `live=${g('r-article').querySelectorAll('img,script,iframe,form,input,style,object,embed').length}`,
    `ran=${'__pwned' in window}`, `markup=${all.includes('<img src=x onerror=alert(1)>')}`,
    `leak=${banned.filter((w) => all.includes(w)).join('+')}`,
    `dropped=${['a script link', 'a data link', 'the settings'].every((w) => all.includes(w))}`,
    `doc=${location.pathname}`, `page=${document.title}`,
  ].join(';');
})()"#;

/// Commands of the other pages, and malformed reader ones: none may do
/// anything.
const READER_FOREIGN_JS: &str = "(() => { for (const m of ['st-engine:bing', 'ov-clear-data', \
  'nav:https://example.org/from-reader', 'new-tab', 'menu-pick:exit', 'up-start', 'rd-link:999', 'rd-link:-1', \
  'rd-close:1', 'rd-ready:x']) window.ipc.postMessage(m); return 'sent'; })()";

/// The page of the active tab's reader view.
fn reader_view(app: &App) -> Option<&wry::WebView> {
    app.win().tabs.active().and_then(|id| crate::reader::view(app, id))
}

/// The same as `in_page`, in the reader view.
fn in_reader(js: fn() -> String, ok: fn(&str) -> bool) -> Script {
    Script { view: reader_view, js, ok }
}

/// The reader view is up and has drawn its page.
fn reader_drawn() -> Gate {
    Gate::app(|app| reader_view(app).is_some_and(visible))
        .and(in_reader(|| READER_DRAWN_JS.to_string(), |r| r == "true"))
}

/// The active tab has no reader view, nor one being made.
fn reader_gone(app: &App) -> bool {
    app.win().tabs.active().is_some_and(|id| !crate::reader::is_open(app, id))
}

/// Clicks `selector` in the reader view, with Ctrl held if `ctrl`.
fn reader_click(app: &App, selector: &str, ctrl: bool) {
    if let Some(v) = reader_view(app) {
        let _ = v.evaluate_script(&format!(
            "document.querySelector('{selector}').dispatchEvent(new MouseEvent('click', \
             {{ bubbles: true, cancelable: true, ctrlKey: {ctrl} }}))"
        ));
    }
}

/// The tab's page is what is on screen: no reader view, and the strip's back
/// button is the page's own again.
fn page_is_back(app: &App) -> bool {
    reader_gone(app)
        && page_view(app).is_some_and(visible)
        && app.win().tabs.active().and_then(|id| app.win().tabs.get(id)).is_some_and(|t| !t.reading)
}

/// The menu's reader row: its text, and whether it is greyed.
fn check_reader_row(app: &App, name: &'static str, text: String, greyed: bool) {
    let js = "(() => { const b = document.getElementById('m-reader'); \
              return `text=${b.firstChild.textContent};greyed=${b.disabled}`; })()";
    overlay_eval(app, name, js, move |r| {
        check(name, field(&r, "text") == text && field(&r, "greyed") == greyed.to_string(), &r);
    });
}

/// The gates of the reader-view suite.
fn reader_gate(n: u32) -> Option<Gate> {
    Some(match n {
        // Its own start: one window, its tab's load over.
        632 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        633 => Gate::app(|app| loaded(app, READER_ARTICLE_URL) && answered()),
        // Ctrl+Shift+U (step 633) brought the reader up.
        634 => reader_drawn(),
        // What the reader posted (step 634) was asked for before its answer.
        635 => Gate::app(|_| answered()),
        // The Ctrl+click (step 635) opened a tab.
        636 => Gate::app(|app| app.win().tabs.len() == 2 && answered()),
        // Back (step 636) left the reader.
        637 => Gate::app(|app| app.win().tabs.len() == 1 && reader_gone(app) && answered()),
        638 => Gate::app(|app| overlay_shows(app, Mode::Menu)),
        639 => reader_drawn(),
        640 => Gate::app(|app| overlay_shows(app, Mode::Menu)),
        641 => Gate::app(|app| reader_gone(app) && answered()),
        642 => reader_drawn(),
        // The link's click (step 642) loaded its address in the page.
        643 => Gate::app(|app| reader_gone(app) && loaded(app, "https://example.org/next") && answered()),
        644 => reader_drawn(),
        // Step 644's script must answer before the load ends its view.
        645 => Gate::app(|_| answered()),
        646 => Gate::app(|app| loaded(app, READER_ARTICLE_URL) && answered()),
        647 => reader_drawn(),
        // The page's `pushState` (step 647) closed the reader.
        648 => Gate::app(|app| reader_gone(app) && active_url(app).ends_with("/other") && answered()),
        649 => reader_drawn(),
        650 => Gate::app(|app| app.win().tabs.len() == 2 && idle(app) && answered()),
        651 => Gate::app(|app| reader_view(app).is_some_and(visible)),
        652 => Gate::app(|app| app.win().tabs.len() == 1 && answered()),
        653 => Gate::app(|app| overlay_shows(app, Mode::Menu)),
        // The finale's gate is `address_bar_gate`'s `FINAL_STEP`.
        _ => return None,
    })
}

fn reader_step(app: &mut App, n: u32) {
    use crate::settings::Engine;
    app.wins.select(WinId::FIRST);
    let active = app.win().tabs.active();
    match n {
        632 => {
            // Its own start: one tab, no overlay, on a page with an article.
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            // The article's link carries a tracking parameter. Dropping those is
            // on here whatever the suites before left (`settings` turns it off):
            // put back in step 653.
            crate::privacy::set(app.settings.value.https_only, true, app.settings.value.gpc);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(READER_ARTICLE_URL.into())));
        }
        633 => {
            let shortcut = press(app, vk::U, CTRL_SHIFT);
            check(
                "ctrl-shift-u-is-the-reader-view",
                shortcut == Some(Shortcut::Reader) && reader_view(app).is_none(),
                format!("{shortcut:?}"),
            );
        }
        634 => {
            let over_the_page = reader_view(app).zip(page_view(app)).is_some_and(|(reader, page)| {
                visible(reader)
                    && !visible(page)
                    && format!("{:?}", reader.bounds().ok()) == format!("{:?}", page.bounds().ok())
            });
            check(
                "reader-takes-the-pages-place-in-a-private-profile",
                over_the_page
                    && reader_view(app).is_some_and(crate::native::is_private)
                    && active_url(app) == READER_ARTICLE_URL
                    && active.and_then(|id| app.win().tabs.get(id)).is_some_and(|t| t.reading),
                tab_summary(app),
            );
            eval(reader_view(app), "reader-draws-the-article", READER_PAGE_JS, |r| {
                check(
                    "reader-shows-title-byline-and-blocks",
                    field(&r, "title") == "The keeper's log"
                        && field(&r, "by") == "Ada Writer"
                        && field(&r, "p") == "3"
                        && field(&r, "h2") == "1"
                        && field(&r, "quote") == "1"
                        && field(&r, "li") == "2"
                        && field(&r, "pre") == "1"
                        && field(&r, "lines") == "true"
                        && field(&r, "em") == "1"
                        && field(&r, "strong") == "1",
                    &r,
                );
                check(
                    "reader-has-the-language-title-and-focus-of-the-article",
                    field(&r, "lang") == "en"
                        && field(&r, "page") == "The keeper's log"
                        && field(&r, "focus") == "r-article"
                        && field(&r, "doc") == "/reader.html",
                    &r,
                );
                check(
                    "reader-keeps-only-web-links-outside-taser",
                    field(&r, "links") == "1"
                        && field(&r, "href") == "https://example.org/next?utm_source=keeper"
                        && field(&r, "dropped") == "true",
                    &r,
                );
                check(
                    "reader-draws-nothing-live-and-nothing-hidden-from-a-hostile-page",
                    field(&r, "live") == "0"
                        && field(&r, "ran") == "false"
                        && field(&r, "markup") == "true"
                        && field(&r, "leak").is_empty(),
                    &r,
                );
            });
            eval(reader_view(app), "reader-posts-other-commands", READER_FOREIGN_JS, |_| {});
            app.handle(UserEvent::Shortcut(here(app), Shortcut::Page(PageKey::ZoomIn)));
        }
        635 => {
            check(
                "reader-page-reaches-no-other-channel",
                app.settings.value.engine == Engine::DuckDuckGo
                    && overlay_closed(app)
                    && app.win().tabs.len() == 1
                    && app.wins.len() == 1
                    && !app.quit
                    && active_url(app) == READER_ARTICLE_URL
                    && reader_view(app).is_some_and(visible),
                format!("{}; {:?}", tab_summary(app), app.win().overlay.mode),
            );
            let zoom = f64::from(tab_zoom(app)) / 100.0;
            let reader = reader_view(app).and_then(crate::native::zoom_factor);
            let strip = crate::native::zoom_factor(&app.win().ui);
            check(
                "reader-zooms-with-its-tab-and-the-strip-does-not",
                zoom > 1.0
                    && reader.is_some_and(|z| (z - zoom).abs() < 0.001)
                    && strip.is_some_and(|z| (z - 1.0).abs() < 0.001),
                format!("tab {zoom}, reader {reader:?}, strip {strip:?}"),
            );
            app.handle(UserEvent::Shortcut(here(app), Shortcut::Page(PageKey::ZoomReset)));
            reader_click(app, "#r-body a", true);
        }
        636 => {
            let new = app.win().tabs.nth(1);
            check(
                "reader-ctrl-click-opens-the-link-in-a-background-tab",
                new != active
                    && new.and_then(|id| app.win().tabs.get(id)).is_some_and(|t| t.url == "https://example.org/next")
                    && reader_view(app).is_some_and(visible),
                tab_summary(app),
            );
            if let Some(id) = new {
                app.close_tab(id, false);
            }
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Back));
        }
        637 => {
            check(
                "back-leaves-the-reader-and-the-page-stays",
                page_is_back(app) && active_url(app) == READER_ARTICLE_URL,
                tab_summary(app),
            );
            press(app, vk::F, ALT);
        }
        638 => {
            let text = crate::i18n::t("menu.reader");
            check_reader_row(app, "menu-offers-the-reader-view-on-a-page", text.to_string(), false);
            overlay_click(app, "[data-item=reader-view]");
        }
        639 => {
            check(
                "menu-row-opens-the-reader-view",
                reader_view(app).is_some_and(visible) && overlay_closed(app),
                format!("{:?}", app.win().overlay.mode),
            );
            press(app, vk::F, ALT);
        }
        640 => {
            let text = crate::i18n::t("reader.back");
            check_reader_row(app, "menu-row-leaves-the-reader-while-it-is-up", text.to_string(), false);
            crate::menu::toggle(app);
            app.focus_after_switch();
            reader_click(app, "#r-back", false);
        }
        641 => {
            let saved = crate::session::Session::capture(&app.win().tabs).tabs;
            let urls: Vec<&str> = saved.iter().map(|t| t.url.as_str()).collect();
            check(
                "readers-back-button-shows-the-page-and-the-session-keeps-its-address",
                page_is_back(app) && urls == [READER_ARTICLE_URL],
                format!("{}; {urls:?}", tab_summary(app)),
            );
            press(app, vk::U, CTRL_SHIFT);
        }
        642 => {
            // What the page's plain click sends (`rd-link:0`), looked at
            // before anything of the link's page can have arrived.
            if let Some(id) = active {
                let follow = crate::reader::Event::Command(crate::commands::ReaderCmd::Link(0));
                app.handle(UserEvent::Reader(id, follow));
            }
            check(
                "reader-link-does-not-name-itself-before-its-page-is-up",
                reader_gone(app) && active_url(app) == READER_ARTICLE_URL,
                tab_summary(app),
            );
        }
        643 => {
            check("reader-link-loads-in-the-page", page_is_back(app) && app.win().tabs.len() == 1, tab_summary(app));
            // Cleaned before the load: a navigation stopped in its hook has
            // sent its request already. (Ctrl+click asked for it as well.)
            let asked: Vec<String> =
                crate::testhosts::seen().into_iter().filter(|r| r.contains("example.org /next")).collect();
            check(
                "reader-link-asks-for-the-cleaned-address-only",
                !asked.is_empty() && !asked.iter().any(|r| r.contains("utm_source")),
                format!("{asked:?}"),
            );
            press(app, vk::U, CTRL_SHIFT);
        }
        644 => {
            let none = crate::i18n::t("reader.none").to_string();
            let js = "(() => { const g = (id) => document.getElementById(id); \
                      return `none=${g('r-none').hidden};article=${g('r-article').hidden};page=${document.title}`; })()";
            eval(reader_view(app), "page-without-an-article-says-so", js, move |r| {
                check(
                    "page-without-an-article-says-so",
                    field(&r, "none") == "false" && field(&r, "article") == "true" && field(&r, "page") == none,
                    &r,
                );
            });
        }
        // Loading another address leaves the reader that is up.
        645 => app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(READER_ARTICLE_URL.into()))),
        646 => {
            press(app, vk::U, CTRL_SHIFT);
        }
        647 => page_js(app, "history.pushState(null, '', '/other')"),
        648 => {
            check("an-address-change-closes-the-reader", page_is_back(app), tab_summary(app));
            press(app, vk::U, CTRL_SHIFT);
        }
        649 => {
            remember("rd-tab", active.map_or(-1, |id| id as i64));
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        650 => {
            let tab = recall("rd-tab") as TabId;
            check(
                "reader-hides-with-its-tab",
                crate::reader::view(app, tab).is_some_and(|v| !visible(v)),
                tab_summary(app),
            );
            app.activate(tab);
        }
        651 => {
            check("reader-returns-with-its-tab", reader_view(app).is_some_and(visible), tab_summary(app));
            if let Some(id) = active {
                app.close_tab(id, false);
            }
        }
        652 => {
            check(
                "closing-the-tab-drops-its-reader",
                app.win().readers.is_empty() && app.win().tabs.len() == 1,
                format!("{} readers; {}", app.win().readers.len(), tab_summary(app)),
            );
            press(app, vk::F, ALT);
        }
        653 => {
            let text = crate::i18n::t("menu.reader");
            check_reader_row(app, "menu-greys-the-reader-view-where-there-is-no-page", text.to_string(), true);
            let s = &app.settings.value;
            crate::privacy::set(s.https_only, s.strip_params, s.gpc);
            // Two tabs for the finale, which closes them.
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
        }
        _ => {}
    }
}

// ---- Sign-in start and site permissions (suite `signin-sites`) ----
//
// The registry calls go to this process's own keys under
// `HKCU\Software\TaserTest` (`autostart::Keys::current`), which Windows does
// not run anything from, and which the suite and `finish_run` remove.

/// "Open Taser when Windows starts": the switch and the line under it.
const SIGNIN_JS: &str = "(() => { const s = document.getElementById('s-signin'); \
    const n = document.getElementById('s-signin-note'); \
    return `on=${s.checked};disabled=${s.disabled};note=${n.hidden ? '' : n.textContent}`; })()";

const SIGNIN_NOTE_JS: &str = "String(!document.getElementById('s-signin-note').hidden)";

/// The rows of the two sites the steps save a permission for: whether each
/// is there, what example.com's says, whether its button is named with the
/// site, whether the list is shown and named, whether its question is up, and
/// where the focus is.
const SITES_JS: &str = "(() => { const ul = document.getElementById('s-sites'); \
    const row = (o) => ul.querySelector(`li[data-origin=\"${o}\"]`); const r = row('https://example.com'); \
    const b = r && r.querySelector('[data-act=ask]'); \
    const named = !!b && b.getAttribute('aria-labelledby').split(' ').every((i) => !!document.getElementById(i)); \
    return `com=${!!r};org=${!!row('https://example.org')};says=${r ? r.querySelector('.set-hint').textContent : ''};\
named=${named};list=${!ul.hidden && !!ul.getAttribute('aria-labelledby')};\
asking=${!!r && !r.querySelector('[data-part=confirm]').hidden};focus=${document.activeElement.dataset.act || ''}`; })()";

const BOTH_ROWS_JS: &str = "String(document.querySelectorAll('li[data-origin=\"https://example.com\"], \
    li[data-origin=\"https://example.org\"]').length)";

const ASKING_JS: &str = "String([...document.querySelectorAll('#s-sites [data-part=confirm]')].some((e) => !e.hidden))";

/// The page's status line.
const SETTINGS_STATUS_JS: &str = "document.getElementById('s-status').textContent";

/// What the web page at example.com still holds.
const SITE_DATA_JS: &str =
    "`cookie=${document.cookie.includes('xbst=1')};stored=${localStorage.getItem('xbst') === '1'}`";

/// Stores what the steps then look for.
const SITE_STORE_JS: &str = "(document.cookie = 'xbst=1; max-age=600; path=/; Secure', localStorage.setItem('xbst', '1'), \
    String(document.cookie.includes('xbst=1')))";

/// A cookie for the whole domain (`Domain=`), and whether it is there.
const DOMAIN_COOKIE_STORE_JS: &str =
    "(document.cookie = 'xbdm=1; Domain=example.com; max-age=600; path=/; Secure', 'set')";
const DOMAIN_COOKIE_JS: &str = "String(document.cookie.includes('xbdm=1'))";

fn signin_status() -> crate::autostart::Status {
    let exe = crate::autostart::this_exe().unwrap_or_default();
    crate::autostart::status(&crate::autostart::Keys::current(), &exe)
}

/// Whether the settings page's list is read and has `origin`.
fn site_listed(app: &App, origin: &str) -> Option<bool> {
    app.settings.sites.listed().map(|sites| sites.contains(&origin))
}

/// The gates of the signin-sites suite.
fn signin_sites_gate(n: u32) -> Option<Gate> {
    use crate::autostart::Status;
    use crate::settings::Section;
    fn startup_drawn(app: &App) -> bool {
        settings_shows(app) && settings_section_is(app, Section::Startup)
    }
    fn note_shown() -> Script {
        in_settings(|| SIGNIN_NOTE_JS.to_string(), |r| r == "true")
    }
    Some(match n {
        // Its own start: one tab with a page, nothing asked, the window restored.
        654 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        655 => Gate::app(startup_drawn).and(in_settings(|| SETTINGS_DRAWN_JS.to_string(), |r| r == "true")),
        // The switch (step 655) reached the registry.
        656 => Gate::app(|_| signin_status() == Status::On && answered()),
        657 => Gate::app(startup_drawn).and(note_shown()),
        // The switch (step 657) removed the value.
        658 => Gate::app(|_| signin_status() == Status::Off && answered()),
        659 => Gate::app(startup_drawn).and(note_shown()),
        660 => Gate::app(|app| loaded(app, "https://example.com") && answered()),
        // WebView2 saved both permissions.
        661 => Gate::app(|_| recall("ss-saved") == 2 && answered()),
        662 => Gate::app(|app| settings_shows(app) && site_listed(app, "https://example.org") == Some(true))
            .and(in_settings(|| BOTH_ROWS_JS.to_string(), |r| r == "2")),
        663 => Gate::app(|app| site_listed(app, "https://example.org") == Some(false))
            .and(in_settings(|| BOTH_ROWS_JS.to_string(), |r| r == "1")),
        664 => Gate::app(|_| answered()).and(in_settings(|| ASKING_JS.to_string(), |r| r == "true")),
        665 => Gate::app(|_| answered()).and(in_settings(|| ASKING_JS.to_string(), |r| r == "false")),
        // WebView2 answered the deletion (the last status named the other site).
        666 => Gate::script(in_settings(|| SETTINGS_STATUS_JS.to_string(), |r| r.contains("https://example.com"))),
        667 => Gate::app(|app| site_listed(app, "https://example.com") == Some(false)),
        668 => Gate::app(|_| answered()),
        _ => return None,
    })
}

fn signin_sites_step(app: &mut App, n: u32) {
    use crate::autostart::{self, Keys, Status};
    use crate::settings::Section;
    app.wins.select(WinId::FIRST);
    let keys = Keys::current();
    let exe = autostart::this_exe().unwrap_or_default();
    match n {
        654 => {
            app.foreground = None;
            crate::overlay::close(app);
            close_extra_tabs(app);
            if let Some(first) = app.win().tabs.nth(0) {
                remember("ss-first", first as i64);
            }
            if let Err(e) = autostart::delete_test_keys(&keys) {
                log(&format!("INFO the test's registry keys were not removed: {e}"));
            }
            crate::settings::open(app, Some(Section::Startup));
        }
        655 => {
            let status = signin_status();
            settings_eval(app, "signin-switch-is-off-until-the-user-turns-it-on", SIGNIN_JS, move |r| {
                check(
                    "signin-switch-is-off-until-the-user-turns-it-on",
                    status == Status::Off
                        && field(&r, "on") == "false"
                        && field(&r, "disabled") == "false"
                        && field(&r, "note").is_empty(),
                    format!("{status:?}; {r}"),
                );
            });
            settings_click(app, "#s-signin");
        }
        656 => {
            let status = signin_status();
            // Windows' own Run key, only read: it must not start this build.
            let real = autostart::status(&Keys::under("Software"), &exe);
            settings_eval(app, "signin-switch-writes-a-test-key-and-not-windows-own", SIGNIN_JS, move |r| {
                check(
                    "signin-switch-writes-a-test-key-and-not-windows-own",
                    status == Status::On && !matches!(real, Status::On | Status::Blocked) && field(&r, "on") == "true",
                    format!("{status:?}; real {real:?}; {r}"),
                );
            });
            if let Err(e) = autostart::set_test_approval(&keys, 3) {
                log(&format!("INFO the approval was not written: {e}"));
            }
            // As when the user comes back from Task Manager.
            settings_js(app, "window.dispatchEvent(new Event('focus'))");
        }
        657 => {
            let status = signin_status();
            settings_eval(app, "signin-turned-off-in-windows-is-shown", SIGNIN_JS, move |r| {
                check(
                    "signin-turned-off-in-windows-is-shown",
                    status == Status::Blocked
                        && field(&r, "on") == "true"
                        && field(&r, "note") == crate::i18n::t("settings.signin.blocked"),
                    format!("{status:?}; {r}"),
                );
            });
            settings_click(app, "#s-signin");
        }
        658 => {
            let status = signin_status();
            settings_eval(app, "signin-switch-off-removes-the-value", SIGNIN_JS, move |r| {
                check(
                    "signin-switch-off-removes-the-value",
                    status == Status::Off && field(&r, "on") == "false" && field(&r, "note").is_empty(),
                    format!("{status:?}; {r}"),
                );
            });
            if let Err(e) = autostart::set(&keys, r"C:\Elsewhere\taser.exe", true) {
                log(&format!("INFO the other value was not written: {e}"));
            }
            settings_js(app, "window.dispatchEvent(new Event('focus'))");
        }
        659 => {
            settings_eval(app, "signin-says-when-the-value-starts-another-program", SIGNIN_JS, |r| {
                let want = crate::i18n::tf("settings.signin.elsewhere", &[("path", r"C:\Elsewhere\taser.exe")]);
                check(
                    "signin-says-when-the-value-starts-another-program",
                    field(&r, "on") == "false" && field(&r, "note") == want,
                    &r,
                );
            });
            if let Err(e) = autostart::delete_test_keys(&keys) {
                log(&format!("INFO the test's registry keys were not removed: {e}"));
            }
            app.activate(recall("ss-first") as TabId);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate("https://example.com/".into())));
        }
        660 => {
            eval(app.content_view(), "sites-a-page-stores-data", SITE_STORE_JS, |r| {
                if r != "true" {
                    log(&format!("INFO the page stored no cookie: {r}"));
                }
            });
            eval(app.content_view(), "sites-a-page-stores-a-domain-cookie", DOMAIN_COOKIE_STORE_JS, |r| {
                if r != "set" {
                    log(&format!("INFO the page stored no domain cookie: {r}"));
                }
            });
            remember("ss-domain", 0);
            remember("ss-saved", 0);
            if let Some(view) = app.content_view() {
                // Location (3) refused to one site, camera (2) allowed to another.
                for (kind, origin, state) in [(3, "https://example.com", 2), (2, "https://example.org", 1)] {
                    crate::native::set_site_permission(view, kind, origin, state, |ok| {
                        if ok {
                            remember("ss-saved", recall("ss-saved") + 1);
                        }
                    });
                }
            }
        }
        // The page asks again, as it does when it is shown anew, just as
        // another section is chosen: its message arrives after the choice.
        661 => {
            settings_js(app, "window.dispatchEvent(new Event('focus'))");
            crate::settings::open(app, Some(Section::Sites));
        }
        662 => {
            check(
                "sites-a-re-read-on-the-way-keeps-the-section-chosen",
                settings_section_is(app, Section::Sites),
                "the section after the page asked again",
            );
            settings_eval(app, "sites-list-shows-each-site-and-what-it-may", SITES_JS, |r| {
                let says = crate::i18n::tf("settings.sites.blocked", &[("name", crate::i18n::t("site.perm.location"))]);
                check(
                    "sites-list-shows-each-site-and-what-it-may",
                    field(&r, "com") == "true" && field(&r, "org") == "true" && field(&r, "says") == says,
                    &r,
                );
                check(
                    "sites-row-buttons-are-named-with-their-site",
                    field(&r, "named") == "true" && field(&r, "list") == "true" && field(&r, "asking") == "false",
                    &r,
                );
            });
            settings_click(app, "li[data-origin=\"https://example.org\"] [data-act=reset]");
        }
        663 => {
            let gone = site_listed(app, "https://example.org") == Some(false);
            let kept = site_listed(app, "https://example.com") == Some(true);
            settings_eval(app, "sites-reset-takes-away-that-sites-permissions-alone", SITES_JS, move |r| {
                check(
                    "sites-reset-takes-away-that-sites-permissions-alone",
                    gone && kept && field(&r, "com") == "true" && field(&r, "org") == "false",
                    format!("gone {gone}; kept {kept}; {r}"),
                );
            });
            settings_click(app, "li[data-origin=\"https://example.com\"] [data-act=ask]");
        }
        664 => {
            eval(app.content_view(), "sites-the-domain-cookie-is-there-before", DOMAIN_COOKIE_JS, |r| {
                remember("ss-domain", i64::from(r == "true"));
            });
            settings_eval(app, "sites-delete-data-asks-first", SITES_JS, |r| {
                check("sites-delete-data-asks-first", field(&r, "asking") == "true" && field(&r, "focus") == "no", &r);
            });
            eval(app.content_view(), "sites-nothing-is-deleted-before-the-answer", SITE_DATA_JS, |r| {
                check(
                    "sites-nothing-is-deleted-before-the-answer",
                    field(&r, "cookie") == "true" && field(&r, "stored") == "true",
                    &r,
                );
            });
            settings_js(
                app,
                "document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))",
            );
        }
        665 => {
            settings_eval(app, "sites-escape-closes-the-question", SITES_JS, |r| {
                check(
                    "sites-escape-closes-the-question",
                    field(&r, "asking") == "false" && field(&r, "focus") == "ask",
                    &r,
                );
            });
            eval(app.content_view(), "sites-a-cancelled-deletion-keeps-the-data", SITE_DATA_JS, |r| {
                check(
                    "sites-a-cancelled-deletion-keeps-the-data",
                    field(&r, "cookie") == "true" && field(&r, "stored") == "true",
                    &r,
                );
            });
            settings_click(app, "li[data-origin=\"https://example.com\"] [data-act=ask]");
            settings_click(app, "li[data-origin=\"https://example.com\"] [data-act=yes]");
        }
        666 => {
            let kept = site_listed(app, "https://example.com") == Some(true);
            settings_eval(app, "sites-the-page-says-the-data-was-deleted", SETTINGS_STATUS_JS, move |r| {
                let want = crate::i18n::tf("settings.sites.cleared", &[("site", "https://example.com")]);
                check("sites-the-page-says-the-data-was-deleted", kept && r == want, format!("listed {kept}; {r}"));
            });
            eval(app.content_view(), "sites-delete-data-removes-cookies-and-storage", SITE_DATA_JS, |r| {
                check(
                    "sites-delete-data-removes-cookies-and-storage",
                    field(&r, "cookie") == "false" && field(&r, "stored") == "false",
                    &r,
                );
            });
            // Recorded, not judged: whether the deletion reaches a cookie set
            // for the whole domain is not known.
            eval(app.content_view(), "sites-delete-data-domain-cookie-outcome-is-recorded", DOMAIN_COOKIE_JS, |r| {
                log(&format!("INFO the Domain= cookie after \"Delete this site's data\": survived={r}"));
                check(
                    "sites-delete-data-domain-cookie-outcome-is-recorded",
                    recall("ss-domain") == 1 && (r == "true" || r == "false"),
                    format!("there before {}; survived={r}", recall("ss-domain")),
                );
            });
            settings_click(app, "li[data-origin=\"https://example.com\"] [data-act=reset]");
        }
        667 => {
            eval(app.content_view(), "sites-a-page-stores-data-again", SITE_STORE_JS, |r| {
                if r != "true" {
                    log(&format!("INFO the page stored no cookie: {r}"));
                }
            });
        }
        // A command the page would not send: the site is no longer listed.
        668 => settings_js(app, "window.ipc.postMessage('st-siteclear:https://example.com')"),
        669 => {
            eval(app.content_view(), "sites-command-for-an-unlisted-site-does-nothing", SITE_DATA_JS, |r| {
                check(
                    "sites-command-for-an-unlisted-site-does-nothing",
                    field(&r, "cookie") == "true" && field(&r, "stored") == "true",
                    &r,
                );
            });
            // A second tab for the next suite to close.
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::NewTab));
            close_settings(app);
        }
        _ => {}
    }
}

// ------------------------------------------------------------- tab groups

const GROUP_A: &str = "https://example.org/?g=a";
const GROUP_B: &str = "https://example.org/?g=b";
const GROUP_C: &str = "https://example.org/?g=c";
const GROUP_D: &str = "https://example.org/?g=d";
const GROUP_CHILD: &str = "https://example.org/?g=child";

/// The strip's tabs and chips: `order` (`t<id>`, hidden ones with `-`, and
/// `c<group>`), the first chip as drawn (`text`, `label`, `open`, `tip`, `color`,
/// and `whole`: its name is not cut short),
/// whether the first grouped tab's line has the chip's colour (`line`), and
/// whether a chip has the keyboard (`chipfocus`).
const STRIP_GROUPS_JS: &str = "(() => { const list = document.getElementById('tablist'); \
    const c = list.querySelector('.chip'), tabs = [...list.querySelectorAll('[role=tab]')]; \
    const marked = tabs.find((t) => t.dataset.color && !t.hidden), gl = marked && marked.querySelector('.gline'); \
    const order = [...list.children].map((e) => e.getAttribute('role') === 'tab' \
        ? 't' + e.dataset.id + (e.hidden ? '-' : '') : 'c' + e.dataset.group).join(','); \
    return `tabs=${tabs.length};chips=${list.querySelectorAll('.chip').length};order=${order};\
text=${c?.textContent ?? ''};label=${c?.getAttribute('aria-label') ?? ''};open=${c?.getAttribute('aria-expanded') ?? ''};\
tip=${c?.title ?? ''};whole=${!!c && c.firstElementChild.scrollWidth <= c.firstElementChild.clientWidth};\
color=${c?.dataset.color ?? ''};\
line=${!!gl && gl.offsetWidth > 0 && getComputedStyle(gl).borderBottomColor === getComputedStyle(c).backgroundColor};\
chipfocus=${document.activeElement === c}`; })()";

/// The tab menu's group items: which are offered, the first "Add to group"
/// row, and whether all of the menu fits its box.
const TAB_MENU_GROUPS_JS: &str = "(() => { const q = (id) => document.getElementById(id); \
    const add = [...q('t-group-add').children], m = q('tab-menu'); \
    return `shown=${!m.hidden};new=${!q('t-group-new').hidden};remove=${!q('t-group-remove').hidden};\
add=${add.length};row=${add[0]?.textContent ?? ''};text=${q('t-group-new').textContent};\
fits=${m.scrollHeight <= m.clientHeight}`; })()";

/// The group menu as drawn: `focus` is the id or colour of what has the
/// keyboard, `stops` how many swatches Tab reaches.
const GROUP_MENU_JS: &str = "(() => { const q = (id) => document.getElementById(id), m = q('group-menu'); \
    const sw = [...document.querySelectorAll('#g-colors button')], on = sw.find((b) => b.ariaChecked === 'true'); \
    return `shown=${!m.hidden};focus=${document.activeElement.id || document.activeElement.dataset.color || ''};\
name=${q('g-name').value};color=${on?.dataset.color};stops=${sw.filter((b) => b.tabIndex === 0).length};\
items=${[q('g-new'), q('g-ungroup'), q('g-close')].map((b) => b.textContent).join('|')};\
fits=${m.scrollHeight <= m.clientHeight}`; })()";

/// A key-down on the strip's first chip.
fn chip_key(app: &App, key: &str, shift: bool) {
    ui_js(
        app,
        &format!(
            "document.querySelector('#tablist .chip').dispatchEvent(new KeyboardEvent('keydown', \
             {{ key: '{key}', shiftKey: {shift}, bubbles: true, cancelable: true }}))"
        ),
    );
}

fn chip_right_click(app: &App) {
    ui_js(
        app,
        "document.querySelector('#tablist .chip').dispatchEvent(new MouseEvent('contextmenu', \
         { bubbles: true, cancelable: true }))",
    );
}

/// Drags tab `id` to halfway between the middles of `left` and `right` (CSS
/// selectors in the tab list), as the pointer events a mouse would send.
fn drag_tab(app: &App, id: TabId, left: &str, right: &str) {
    ui_js(
        app,
        &format!(
            "(() => {{ const at = (s) => document.querySelector('#tablist ' + s).getBoundingClientRect(); \
             const mid = (r) => r.left + r.width / 2; \
             const el = document.querySelector('#tablist [data-id=\"{id}\"]'), from = el.getBoundingClientRect(); \
             const x = (mid(at('{left}')) + mid(at('{right}'))) / 2; \
             const send = (type, clientX) => el.dispatchEvent(new PointerEvent(type, \
             {{ button: 0, pointerId: 1, bubbles: true, cancelable: true, clientX }})); \
             send('pointerdown', mid(from)); send('pointermove', x); send('pointermove', x); send('pointerup', x); }})()"
        ),
    );
}

/// The tab of the window on exactly `url`.
fn tab_at(app: &App, url: &str) -> Option<TabId> {
    let tabs = &app.win().tabs;
    tabs.ids().find(|&id| tabs.get(id).is_some_and(|t| t.url == url))
}

/// The window's first group.
fn first_group(app: &App) -> Option<&crate::tabs::TabGroup> {
    app.win().tabs.groups_in_order().next()
}

/// How an unnamed grey group is named.
fn unnamed_grey() -> String {
    crate::i18n::tf("menu.group-unnamed", &[("color", crate::i18n::t("group.color.grey"))])
}

/// The addresses of the first group's tabs, in strip order.
fn group_urls(app: &App) -> Vec<String> {
    let tabs = &app.win().tabs;
    let members = first_group(app).map(|g| tabs.group_members(g.id)).unwrap_or_default();
    members.into_iter().map(|id| tab_url(app, id)).collect()
}

fn strip_urls(app: &App) -> Vec<String> {
    app.win().tabs.ids().map(|id| tab_url(app, id)).collect()
}

fn recalled_tab(key: &'static str) -> TabId {
    recall(key) as TabId
}

/// Tab `key` (remembered) is in the first group.
fn grouped(app: &App, key: &'static str) -> bool {
    let of = app.win().tabs.get(recalled_tab(key)).and_then(|t| t.group());
    of.is_some() && of == first_group(app).map(|g| g.id)
}

fn collapsed(app: &App) -> bool {
    first_group(app).is_some_and(|g| g.collapsed)
}

/// The gates of the tab-groups suite.
fn tab_groups_gate(n: u32) -> Option<Gate> {
    fn tab_menu() -> Script {
        in_overlay(|| TAB_MENU_GROUPS_JS.to_string(), |r| field(r, "shown") == "true")
    }
    fn group_menu() -> Script {
        in_overlay(|| GROUP_MENU_JS.to_string(), |r| field(r, "shown") == "true" && field(r, "focus") == "g-name")
    }
    fn question() -> Script {
        in_overlay(|| CLOSE_ASK_JS.to_string(), |r| field(r, "shown") == "true" && field(r, "focus") == "ca-no")
    }
    fn strip(ok: fn(&str) -> bool) -> Script {
        in_ui(|| STRIP_GROUPS_JS.to_string(), ok)
    }
    let up = |mode: fn(&App) -> bool| Gate::app(mode);
    let tab_menu_up = || up(|app| overlay_of(app, WinId::FIRST, Mode::TabMenu) && answered()).and(tab_menu());
    let group_menu_up = || up(|app| overlay_of(app, WinId::FIRST, Mode::GroupMenu) && answered()).and(group_menu());
    let question_up = || up(|app| overlay_of(app, WinId::FIRST, Mode::CloseAsk) && answered()).and(question());
    Some(match n {
        670 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        671 => {
            Gate::app(|app| loaded(app, GROUP_A) && app.win().tabs.len() == 4).and(strip(|r| field(r, "tabs") == "4"))
        }
        672 => tab_menu_up(),
        673 => Gate::app(|app| first_group(app).is_some() && answered()).and(strip(|r| field(r, "chips") == "1")),
        674 => up(|app| overlay_of(app, WinId::FIRST, Mode::TabMenu) && answered())
            .and(in_overlay(|| TAB_MENU_GROUPS_JS.to_string(), |r| field(r, "add") == "1")),
        675 => {
            Gate::app(|app| group_urls(app).len() == 2 && answered()).and(strip(|r| field(r, "label").contains('2')))
        }
        676 => group_menu_up(),
        677 => Gate::app(|app| {
            first_group(app).is_some_and(|g| g.name.as_str() == "Work" && g.color == GroupColor::Blue) && answered()
        }),
        678 => Gate::app(|app| overlay_closed(app) && answered())
            .and(strip(|r| field(r, "chipfocus") == "true" && field(r, "text") == "Work")),
        679 => Gate::app(|app| collapsed(app) && loaded(app, GROUP_C) && answered())
            .and(strip(|r| field(r, "open") == "false")),
        680 => Gate::app(|app| app.win().tabs.active() == Some(recalled_tab("tg-c")) && answered()),
        681 => Gate::app(|app| loaded(app, GROUP_B) && !collapsed(app) && answered())
            .and(strip(|r| field(r, "open") == "true")),
        682 => Gate::app(|app| app.win().tabs.len() == 5 && loaded(app, GROUP_CHILD) && answered()),
        683 => Gate::app(|app| app.win().tabs.len() == 6 && idle(app) && answered()),
        684 => Gate::app(|app| app.win().tabs.len() == 5 && loaded(app, GROUP_CHILD) && answered()),
        685 => Gate::app(|_| answered()).and(strip(|r| field(r, "tabs") == "4")),
        686 => Gate::app(|app| grouped(app, "tg-c") && answered()),
        687 => Gate::app(|app| !grouped(app, "tg-d") && answered()),
        688 => Gate::app(|app| collapsed(app) && answered()),
        689 => Gate::app(|app| loaded(app, GROUP_A) && app.win().tabs.len() == 4 && answered())
            .and(strip(|r| field(r, "tabs") == "4" && field(r, "chips") == "1")),
        690 => tab_menu_up(),
        692 | 695 | 699 => group_menu_up(),
        693 | 696 => question_up(),
        691 | 694 => Gate::app(|app| overlay_closed(app) && answered()),
        697 => Gate::app(|app| first_group(app).is_none() && app.win().tabs.len() == 2 && answered())
            .and(strip(|r| field(r, "chips") == "0")),
        698 => Gate::app(|app| app.win().tabs.len() == 3 && idle(app) && answered())
            .and(strip(|r| field(r, "open") == "false")),
        700 => Gate::app(|app| first_group(app).is_none() && overlay_closed(app) && answered())
            .and(strip(|r| field(r, "chips") == "0")),
        _ => return None,
    })
}

fn tab_groups_step(app: &mut App, n: u32) {
    app.wins.select(WinId::FIRST);
    match n {
        670 => {
            // Taser counts as in front whoever uses the desktop: a focus loss
            // would close the close question.
            app.foreground = Some(true);
            crate::overlay::close(app);
            close_extra_tabs(app);
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(GROUP_A.into())));
            for url in [GROUP_B, GROUP_C, GROUP_D] {
                app.add_tab(url, crate::tabs::Placement::End);
            }
            app.mark_dirty();
        }
        671 => {
            for (key, url) in [("tg-a", GROUP_A), ("tg-b", GROUP_B), ("tg-c", GROUP_C), ("tg-d", GROUP_D)] {
                remember(key, tab_at(app, url).map_or(-1, i64::from));
            }
            tab_context_menu(app, recalled_tab("tg-b"));
        }
        672 => {
            overlay_eval(app, "tab-menu-offers-a-new-group", TAB_MENU_GROUPS_JS, |r| {
                check(
                    "tab-menu-offers-a-new-group",
                    field(&r, "new") == "true"
                        && field(&r, "remove") == "false"
                        && field(&r, "add") == "0"
                        && field(&r, "text") == crate::i18n::t("menu.tab-new-group")
                        && field(&r, "fits") == "true",
                    &r,
                );
            });
            overlay_click(app, "#t-group-new");
        }
        673 => {
            let group = first_group(app);
            check(
                "add-to-new-group-makes-a-group-of-one-tab",
                group.is_some_and(|g| g.color == GroupColor::Grey && !g.collapsed && g.name.as_str().is_empty())
                    && group_urls(app) == [GROUP_B],
                app.win().tabs.to_json(),
            );
            let [a, b, c, d] = ["tg-a", "tg-b", "tg-c", "tg-d"].map(recalled_tab);
            let order = format!("t{a},c{},t{b},t{c},t{d}", group.map_or(0, |g| g.id.0));
            ui_eval(app, "strip-draws-the-chip-before-its-tab", STRIP_GROUPS_JS, move |r| {
                let name = unnamed_grey();
                check(
                    "strip-draws-the-chip-before-its-tab",
                    field(&r, "order") == order
                        && field(&r, "text") == name
                        && field(&r, "whole") == "true"
                        && field(&r, "label") == crate::i18n::plural("strip.group-label", 1, &[("name", &name)])
                        && field(&r, "tip") == crate::i18n::plural("strip.group-expanded", 1, &[("name", &name)])
                        && field(&r, "open") == "true"
                        && field(&r, "color") == "grey",
                    &r,
                );
                check("a-grouped-tab-wears-the-groups-colour", field(&r, "line") == "true", &r);
            });
            let note = crate::i18n::tf("strip.tab-in-group", &[("name", &unnamed_grey())]);
            ui_eval(
                app,
                "a-grouped-tabs-name-says-its-group",
                &format!("document.querySelector('#tablist [data-id=\"{b}\"]').getAttribute('aria-label')"),
                move |r| check("a-grouped-tabs-name-says-its-group", r.contains(&note), &r),
            );
            tab_context_menu(app, d);
        }
        674 => {
            overlay_eval(app, "tab-menu-offers-the-windows-groups", TAB_MENU_GROUPS_JS, |r| {
                check(
                    "tab-menu-offers-the-windows-groups",
                    field(&r, "row") == crate::i18n::tf("menu.tab-add-to", &[("name", &unnamed_grey())])
                        && field(&r, "fits") == "true",
                    &r,
                );
            });
            overlay_click(app, "#t-group-add button");
        }
        675 => {
            check(
                "add-to-group-puts-the-tab-next-to-the-others",
                group_urls(app) == [GROUP_B, GROUP_D] && strip_urls(app) == [GROUP_A, GROUP_B, GROUP_D, GROUP_C],
                app.win().tabs.to_json(),
            );
            chip_key(app, "F10", true);
        }
        676 => {
            overlay_eval(app, "shift-f10-on-a-chip-opens-its-menu", GROUP_MENU_JS, |r| {
                let items = ["group.new-tab", "group.ungroup", "group.close"].map(crate::i18n::t).join("|");
                check(
                    "shift-f10-on-a-chip-opens-its-menu",
                    field(&r, "name").is_empty()
                        && field(&r, "color") == "grey"
                        && field(&r, "stops") == "1"
                        && field(&r, "items") == items
                        && field(&r, "fits") == "true",
                    &r,
                );
            });
            overlay_js(
                app,
                "(() => { const i = document.getElementById('g-name'); i.value = 'Work'; \
                 i.dispatchEvent(new Event('input', { bubbles: true })); \
                 document.querySelector('#g-colors [data-color=grey]').dispatchEvent(new KeyboardEvent('keydown', \
                 { key: 'ArrowRight', bubbles: true, cancelable: true })); })()",
            );
        }
        677 => {
            overlay_eval(app, "the-arrow-keys-choose-a-colour", GROUP_MENU_JS, |r| {
                check(
                    "the-arrow-keys-choose-a-colour",
                    field(&r, "color") == "blue" && field(&r, "focus") == "blue" && field(&r, "stops") == "1",
                    &r,
                );
            });
            // Only closing the menu may put the keyboard back on the chip.
            ui_js(app, "document.activeElement?.blur()");
            overlay_js(app, &key_js("Escape"));
        }
        678 => {
            ui_eval(app, "the-chip-shows-its-new-name-and-colour", STRIP_GROUPS_JS, |r| {
                check(
                    "the-chip-shows-its-new-name-and-colour",
                    field(&r, "color") == "blue"
                        && field(&r, "label") == crate::i18n::plural("strip.group-label", 2, &[("name", "Work")])
                        && field(&r, "line") == "true",
                    &r,
                );
                check("esc-puts-the-keyboard-back-on-the-chip", field(&r, "chipfocus") == "true", &r);
            });
            app.activate(recalled_tab("tg-b"));
            ui_js(app, "document.querySelector('#tablist .chip').click()");
        }
        679 => {
            check(
                "collapsing-the-active-group-goes-to-the-tab-after-it",
                app.win().tabs.active() == Some(recalled_tab("tg-c")) && only_active_visible(app),
                app.win().tabs.to_json(),
            );
            let [b, d] = ["tg-b", "tg-d"].map(recalled_tab);
            ui_eval(app, "a-collapsed-group-hides-its-tabs", STRIP_GROUPS_JS, move |r| {
                let order = field(&r, "order");
                check(
                    "a-collapsed-group-hides-its-tabs",
                    order.contains(&format!("t{b}-,t{d}-"))
                        && field(&r, "open") == "false"
                        && field(&r, "tip") == crate::i18n::plural("strip.group-collapsed", 2, &[("name", "Work")]),
                    &r,
                );
            });
            app.activate(recalled_tab("tg-a"));
            press(app, vk::NEXT, CTRL);
        }
        680 => {
            check(
                "ctrl-pgdn-skips-a-collapsed-group",
                collapsed(app) && app.win().tabs.active() == Some(recalled_tab("tg-c")),
                app.win().tabs.to_json(),
            );
            press(app, u32::from(b'2'), CTRL);
        }
        681 => {
            check(
                "activating-a-hidden-tab-expands-its-group",
                app.win().tabs.active() == Some(recalled_tab("tg-b")) && !collapsed(app),
                app.win().tabs.to_json(),
            );
            page_js(app, &format!("window.open('{GROUP_CHILD}')"));
        }
        682 => {
            check(
                "a-tab-opened-from-a-grouped-page-joins-the-group",
                group_urls(app).len() == 3 && group_urls(app).iter().any(|u| u == GROUP_CHILD),
                app.win().tabs.to_json(),
            );
            remember("tg-child", app.win().tabs.active().map_or(-1, i64::from));
            press(app, u32::from(b'T'), CTRL);
        }
        683 => {
            let blank = app.win().tabs.active();
            let tab = blank.and_then(|id| app.win().tabs.get(id));
            check(
                "ctrl-t-at-the-end-does-not-join-a-group",
                tab.is_some_and(|t| t.group().is_none()) && group_urls(app).len() == 3,
                app.win().tabs.to_json(),
            );
            if let Some(id) = blank {
                app.close_tab(id, true);
            }
            app.close_tab(recalled_tab("tg-child"), true);
            press(app, u32::from(b'T'), CTRL_SHIFT);
        }
        684 => {
            check(
                "reopening-a-closed-tab-returns-it-to-its-group",
                group_urls(app).len() == 3 && group_urls(app).iter().any(|u| u == GROUP_CHILD),
                app.win().tabs.to_json(),
            );
            if let Some(id) = tab_at(app, GROUP_CHILD) {
                app.close_tab(id, false);
            }
        }
        685 => {
            let [b, c, d] = ["tg-b", "tg-c", "tg-d"].map(recalled_tab);
            drag_tab(app, c, &format!("[data-id=\"{b}\"]"), &format!("[data-id=\"{d}\"]"));
        }
        686 => {
            check(
                "dragging-a-tab-into-a-group-joins-it",
                group_urls(app) == [GROUP_B, GROUP_C, GROUP_D],
                app.win().tabs.to_json(),
            );
            let [a, d] = ["tg-a", "tg-d"].map(recalled_tab);
            drag_tab(app, d, &format!("[data-id=\"{a}\"]"), ".chip");
        }
        687 => {
            check(
                "dragging-a-tab-out-of-a-group-takes-it-out",
                group_urls(app) == [GROUP_B, GROUP_C] && strip_urls(app) == [GROUP_A, GROUP_D, GROUP_B, GROUP_C],
                app.win().tabs.to_json(),
            );
            app.activate(recalled_tab("tg-a"));
            ui_js(app, "document.querySelector('#tablist .chip').click()");
        }
        688 => restore_saved_groups(app),
        689 => {
            ui_eval(app, "a-restored-group-is-drawn-collapsed", STRIP_GROUPS_JS, |r| {
                check(
                    "a-restored-group-is-drawn-collapsed",
                    field(&r, "open") == "false"
                        && field(&r, "color") == "blue"
                        && field(&r, "text") == "Work"
                        && field(&r, "order").matches('-').count() == 2,
                    &r,
                );
            });
            let a = tab_at(app, GROUP_A);
            remember("tg-a", a.map_or(-1, i64::from));
            send_ui(app, &format!("pin:{}", recalled_tab("tg-a")));
            tab_context_menu(app, recalled_tab("tg-a"));
        }
        690 => {
            overlay_eval(app, "a-pinned-tab-has-no-group-items", TAB_MENU_GROUPS_JS, |r| {
                check(
                    "a-pinned-tab-has-no-group-items",
                    field(&r, "new") == "false" && field(&r, "remove") == "false" && field(&r, "add") == "0",
                    &r,
                );
            });
            // Esc hands the keyboard back to the strip, where a real right click
            // would put it; closed any other way, the hidden menu's late `blur`
            // closes the next one.
            overlay_js(app, &key_js("Escape"));
        }
        691 => chip_right_click(app),
        692 => {
            overlay_eval(app, "right-click-on-a-chip-opens-its-menu", GROUP_MENU_JS, |r| {
                check(
                    "right-click-on-a-chip-opens-its-menu",
                    field(&r, "name") == "Work" && field(&r, "color") == "blue",
                    &r,
                );
            });
            overlay_click(app, "#g-close");
        }
        693 => {
            overlay_eval(app, "close-group-asks-before-several-tabs", CLOSE_ASK_JS, |r| {
                check(
                    "close-group-asks-before-several-tabs",
                    field(&r, "title") == crate::i18n::t("close-ask.group.title")
                        && field(&r, "body") == crate::i18n::plural("close-ask.group.body", 2, &[]),
                    &r,
                );
            });
            overlay_js(app, &key_js("Escape"));
        }
        694 => {
            check("escape-keeps-the-group", group_urls(app) == [GROUP_B, GROUP_C], app.win().tabs.to_json());
            chip_right_click(app);
        }
        695 => overlay_click(app, "#g-close"),
        696 => overlay_click(app, "#ca-yes"),
        697 => {
            check("close-group-closes-its-tabs", strip_urls(app) == [GROUP_A, GROUP_D], app.win().tabs.to_json());
            let (a, d) = (tab_at(app, GROUP_A), tab_at(app, GROUP_D));
            let (Some(a), Some(d)) = (a, d) else { return };
            send_ui(app, &format!("pin:{a}"));
            send_ui(app, &format!("group-new:{d}"));
            let Some(group) = first_group(app).map(|g| g.id.0) else { return };
            send_ui(app, &format!("group-add:{a}:{group}"));
            send_ui(app, &format!("group-toggle:{group}"));
        }
        698 => {
            let active = active_tab(app);
            check(
                "collapsing-the-only-group-opens-a-new-tab",
                active.is_some_and(|t| t.group().is_none() && t.url == "about:blank")
                    && collapsed(app)
                    && group_urls(app).len() == 2,
                app.win().tabs.to_json(),
            );
            chip_right_click(app);
        }
        699 => overlay_click(app, "#g-ungroup"),
        700 => {
            check(
                "ungroup-keeps-the-tabs",
                app.win().tabs.len() == 3
                    && app.win().tabs.ids().all(|id| app.win().tabs.get(id).is_some_and(|t| t.group().is_none())),
                app.win().tabs.to_json(),
            );
            ui_eval(app, "ungrouped-tabs-are-all-shown", STRIP_GROUPS_JS, |r| {
                check("ungrouped-tabs-are-all-shown", !field(&r, "order").contains('-'), &r);
            });
            close_a_group_of_every_tab(app);
            // Two tabs, as the finale needs.
            app.add_tab(GROUP_A, crate::tabs::Placement::End);
            app.mark_dirty();
            app.foreground = None;
        }
        _ => {}
    }
}

/// Puts all of the window's tabs in one group and closes it: the window stays,
/// with a new tab.
fn close_a_group_of_every_tab(app: &mut App) {
    let ids: Vec<TabId> = app.win().tabs.ids().collect();
    let Some((&first, rest)) = ids.split_first() else { return };
    send_ui(app, &format!("group-new:{first}"));
    let Some(group) = first_group(app).map(|g| g.id) else { return };
    for id in rest {
        send_ui(app, &format!("group-add:{id}:{}", group.0));
    }
    let members = app.win().tabs.group_members(group).len();
    crate::tab_groups::close_group(app, group);
    let left = active_tab(app);
    check(
        "closing-a-group-of-every-tab-keeps-the-window",
        members == ids.len()
            && members > 1
            && app.win().tabs.len() == 1
            && left.is_some_and(|t| !ids.contains(&t.id) && t.group().is_none() && t.url == "about:blank"),
        app.win().tabs.to_json(),
    );
}

/// Saves the session with its group, checks the file, and brings the tabs
/// back from it as a start would.
fn restore_saved_groups(app: &mut App) {
    // The full run has "clear on exit" on, which keeps the tabs out of the file.
    let held_clear = std::mem::replace(&mut app.settings.value.exit_clear, false);
    crate::session::save(app);
    app.settings.value.exit_clear = held_clear;
    check("groups-are-flushed", crate::store::flush(Duration::from_secs(2)), "writer did not finish in 2 s");
    let path = app.persist.paths().map(|(s, _)| s).unwrap_or_default();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    check(
        "session-file-keeps-the-group",
        text.contains(r#""groups":[{"name":"Work","color":"blue","collapsed":true}]"#),
        &text,
    );
    let Some(dir) = path.parent() else { return check("restore-brings-the-group-back", false, "no profile") };
    let saved = crate::store::Store::<crate::session::Session>::new(dir).load().value;
    let old: Vec<TabId> = app.win().tabs.ids().collect();
    let restored = crate::session::restore(app, &saved).is_some();
    // Only once the others are there: closing them all would close the window
    // and hide the failure.
    if restored {
        for id in old {
            app.close_tab(id, false);
        }
    }
    let group = first_group(app);
    check(
        "restore-brings-the-group-back",
        restored
            && group.is_some_and(|g| g.name.as_str() == "Work" && g.color == GroupColor::Blue && g.collapsed)
            && group_urls(app) == [GROUP_B, GROUP_C]
            && strip_urls(app) == [GROUP_A, GROUP_D, GROUP_B, GROUP_C]
            && active_url(app) == GROUP_A,
        app.win().tabs.to_json(),
    );
}

// -------------------------------------------------------- recently closed

const RC_KEEP: &str = "https://example.com/?r=keep";
const RC_OLD: &str = "https://example.org/?r=old";
const RC_STAY: &str = "https://example.net/?r=stay";
const RC_NEW: &str = "https://httpbin.org/?r=new";
/// Pages a step puts on the closed-tabs stack as another window's Ctrl+W
/// would, without opening them.
const RC_OTHER: &str = "https://example.com/?r=other";
const RC_LAST: &str = "https://example.com/?r=last";

/// The history list's two blocks: whether the list is up (`section`), the
/// "Recently closed" block (`shown`, its heading `head`, what names its list
/// `by`), its rows (`urls` from their tooltips, their accessible `names`, the
/// `text` they show) and the visits (`visits`: their heading is shown;
/// `visited`: their rows), and what has the focus (`focus`: a closed row's
/// address, else the element's id).
const RC_JS: &str = "(() => { const g = (id) => document.getElementById(id); \
    const rows = [...document.querySelectorAll('#h-closed-list button[data-open]')]; \
    return `section=${!g('history').hidden};shown=${!g('h-closed').hidden};head=${g('h-closed-title').textContent};\
by=${g('h-closed-list').getAttribute('aria-labelledby')};rows=${rows.length};urls=${rows.map((b) => b.title).join('|')};\
names=${rows.map((b) => b.getAttribute('aria-label')).join('|')};\
text=${rows.map((b) => [...b.lastElementChild.children].map((e) => e.textContent).join(' ')).join('|')};\
visits=${!g('h-visits-title').hidden};visited=${g('h-list').children.length};\
focus=${document.activeElement?.closest('#h-closed-list') ? document.activeElement.title : document.activeElement?.id}`; })()";

/// The keys over both blocks, with two closed rows: the index of the row with
/// the focus (all rows, top to bottom) after ↓ from the search box (`down`),
/// two more ↓ (`cross`, in the list `in`), ↑ (`up`), End (`end`: the last row)
/// and Home; `top` has the focus after ↑ from the first row, and `sent` is
/// what Enter in the search box then reports (`postMessage` stood in for, so
/// nothing is opened).
const RC_KEYS_JS: &str = "(() => { const s = document.getElementById('h-search'); \
    const key = (k) => document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { key: k, bubbles: true, cancelable: true })); \
    const all = [...document.querySelectorAll('#h-scroll button[data-open]')], at = () => all.indexOf(document.activeElement); \
    const o = []; s.focus(); key('ArrowDown'); o.push(`down=${at()}`); key('ArrowDown'); key('ArrowDown'); \
    o.push(`cross=${at()}`, `in=${document.activeElement.closest('ul')?.id}`); key('ArrowUp'); o.push(`up=${at()}`); \
    key('End'); o.push(`end=${at() === all.length - 1}`); key('Home'); o.push(`home=${at()}`); \
    key('ArrowUp'); o.push(`top=${document.activeElement.id}`); \
    const wv = window.chrome.webview, real = wv.postMessage, sent = []; \
    try { wv.postMessage = (m) => sent.push(m); } catch (e) {} \
    if (wv.postMessage === real) { o.push('sent=not-replaced'); } else { key('Enter'); o.push(`sent=${sent.join('~')}`); wv.postMessage = real; } \
    return o.join(';'); })()";

/// The second closed row's ×: its tooltip and `name`, then what one click
/// sends (`first`: nothing), shows (`armed`) and is named (`asked`); a second
/// click follows.
const RC_FORGET_JS: &str = "(() => { const b = document.querySelector('#h-closed-list li:nth-child(2) .row-btn'); \
    const wv = window.chrome.webview, real = wv.postMessage, sent = []; \
    const o = [`tip=${b.title}`, `name=${b.getAttribute('aria-label')}`]; b.focus(); \
    try { wv.postMessage = (m) => sent.push(m); } catch (e) {} \
    if (wv.postMessage === real) { o.push('first=not-replaced'); return o.join(';'); } \
    b.click(); wv.postMessage = real; \
    o.push(`first=${sent.length}`, `armed=${b.textContent}`, `asked=${b.getAttribute('aria-label')}`); b.click(); \
    return o.join(';'); })()";

/// Types `text` in the history list's search box.
fn rc_search(app: &App, text: &str) {
    overlay_js(
        app,
        &format!(
            "(() => {{ const s = document.getElementById('h-search'); s.value = '{text}'; \
             s.dispatchEvent(new Event('input', {{ bubbles: true }})); }})()"
        ),
    );
}

/// The closed-tabs stack's addresses, newest first.
fn rc_stack(app: &App) -> Vec<&str> {
    app.closed.newest_first().map(|(_, tab)| tab.url.as_str()).collect()
}

fn rc_history_up(app: &App) -> bool {
    overlay_of(app, WinId::FIRST, Mode::History) && answered()
}

/// The gates of the recently-closed suite.
fn recently_closed_gate(n: u32) -> Option<Gate> {
    fn drawn(ok: fn(&str) -> bool) -> Gate {
        Gate::app(rc_history_up).and(in_overlay(|| RC_JS.to_string(), ok))
    }
    Some(match n {
        701 => Gate::app(|app| app.wins.len() == 1 && !app.win().window.is_maximized() && idle(app) && answered()),
        702 => Gate::app(|app| {
            let pages = [
                (RC_KEEP, "Example Domain"),
                (RC_OLD, "Example Domain"),
                (RC_STAY, "Example Domain"),
                (RC_NEW, "httpbin.org"),
            ];
            answered()
                && pages.iter().all(|&(url, title)| tab_at(app, url).is_some_and(|id| tab_titled(app, id, url, title)))
        }),
        703 | 705 | 708 | 711 | 718 => drawn(|r| field(r, "section") == "true" && field(r, "rows") == "2"),
        704 => drawn(|r| field(r, "shown") == "false"),
        706 => Gate::app(|app| loaded(app, RC_OLD) && overlay_closed(app) && answered())
            .and(in_page(|| "document.hasFocus()".to_string(), |r| r == "true")),
        707 | 710 | 712 | 720 => drawn(|r| field(r, "section") == "true" && field(r, "rows") == "1"),
        709 => Gate::app(|app| !app.closed.refuse_next && rc_history_up(app)),
        713 => Gate::app(|app| answered() && app.wins.len() == 2 && private_ready(app)),
        714 => Gate::app(|app| answered() && private_window(app).is_some_and(|p| overlay_of(app, p, Mode::History)))
            .and(Script { view: private_overlay_view, js: || PRIVATE_HISTORY_JS.to_string(), ok: |r| r == "true" }),
        715 => Gate::app(|_| answered()),
        716 => Gate::app(|app| answered() && app.wins.len() == 1),
        717 => Gate::app(|app| answered() && app.win().tabs.settings_tab().is_some()),
        719 => Gate::app(|app| answered() && overlay_closed(app) && app.win().tabs.settings_tab().is_some()),
        721 => Gate::app(|app| app.history.pages() == 0 && rc_history_up(app))
            .and(in_overlay(|| RC_JS.to_string(), |r| field(r, "visited") == "0" && field(r, "rows") == "0")),
        _ => return None,
    })
}

fn recently_closed_step(app: &mut App, n: u32) {
    app.wins.select(WinId::FIRST);
    match n {
        701 => {
            app.foreground = Some(true);
            crate::overlay::close(app);
            close_extra_tabs(app);
            app.closed.clear();
            app.handle(UserEvent::Ui(WinId::FIRST, UiCommand::Navigate(RC_KEEP.into())));
            for url in [RC_OLD, RC_STAY, RC_NEW] {
                if let Err(e) = app.open_tab(url, crate::tabs::Placement::End, true) {
                    log(&format!("INFO recently closed: {url} did not open: {e}"));
                }
            }
        }
        702 => {
            let (Some(old), Some(stay), Some(new)) = (tab_at(app, RC_OLD), tab_at(app, RC_STAY), tab_at(app, RC_NEW))
            else {
                return;
            };
            send_ui(app, &format!("group-new:{old}"));
            let Some(group) = first_group(app).map(|g| g.id.0) else { return };
            send_ui(app, &format!("group-add:{stay}:{group}"));
            app.close_tab(old, true);
            app.close_tab(new, true);
            // Two key presses have a pass of the event loop between them: the
            // focus a close leaves to `flush` is moved before the list takes it.
            app.flush();
            press(app, u32::from(b'H'), CTRL);
        }
        703 => {
            overlay_eval(app, "recently-closed-rows", RC_JS, |r| {
                check(
                    "recently-closed-block-is-headed-and-above-the-visits",
                    field(&r, "shown") == "true"
                        && field(&r, "head") == crate::i18n::t("history.closed")
                        && field(&r, "by") == "h-closed-title"
                        && field(&r, "visits") == "true",
                    &r,
                );
                check(
                    "recently-closed-rows-are-newest-first",
                    field(&r, "rows") == "2" && field(&r, "urls") == format!("{RC_NEW}|{RC_OLD}"),
                    &r,
                );
                let reopen = |name| crate::i18n::tf("history.reopen", &[("name", name)]);
                check(
                    "recently-closed-rows-are-named-reopen",
                    field(&r, "names") == format!("{}|{}", reopen("httpbin.org"), reopen("Example Domain")),
                    &r,
                );
                check(
                    "recently-closed-rows-show-title-and-address",
                    field(&r, "text") == format!("httpbin.org {RC_NEW}|Example Domain {RC_OLD}"),
                    &r,
                );
            });
            overlay_eval(app, "recently-closed-keys", RC_KEYS_JS, |r| {
                check(
                    "recently-closed-arrows-run-through-both-blocks",
                    field(&r, "down") == "0"
                        && field(&r, "cross") == "2"
                        && field(&r, "in") == "h-list"
                        && field(&r, "up") == "1"
                        && field(&r, "end") == "true"
                        && field(&r, "home") == "0"
                        && field(&r, "top") == "h-search",
                    &r,
                );
                let sent = field(&r, "sent");
                check(
                    "recently-closed-enter-in-search-still-opens-a-visit",
                    sent.strip_prefix("ov-open:").is_some_and(|rest| rest.ends_with(":0") && !rest.contains('~')),
                    &r,
                );
            });
            rc_search(app, "httpbin");
        }
        704 => {
            overlay_eval(app, "recently-closed-a-search-hides-the-block", RC_JS, |r| {
                check(
                    "recently-closed-a-search-hides-the-block",
                    field(&r, "shown") == "false"
                        && field(&r, "rows") == "0"
                        && field(&r, "visits") == "false"
                        && field(&r, "visited") != "0",
                    &r,
                );
            });
            rc_search(app, "");
        }
        705 => {
            // Another window closes a tab while the list is up: the row's
            // place in the stack is no longer its place in the list.
            app.closed.push(RC_OTHER, 0);
            overlay_click(app, "#h-closed-list li:nth-child(2) button");
        }
        706 => {
            check(
                "recently-closed-click-reopens-the-tab-the-row-showed",
                active_url(app) == RC_OLD && tab_at(app, RC_NEW).is_none() && tab_at(app, RC_OTHER).is_none(),
                app.win().tabs.to_json(),
            );
            let group = |url| tab_at(app, url).and_then(|id| app.win().tabs.get(id)).and_then(|t| t.group());
            check(
                "recently-closed-reopens-into-its-group",
                strip_urls(app) == [RC_KEEP, RC_OLD, RC_STAY]
                    && group(RC_STAY).is_some()
                    && group(RC_OLD) == group(RC_STAY),
                app.win().tabs.to_json(),
            );
            let closed = overlay_closed(app);
            page_eval(app, "recently-closed-click-leaves-the-page", "String(document.hasFocus())", move |r| {
                check(
                    "recently-closed-click-closes-the-list-and-focuses-the-page",
                    closed && r == "true",
                    format!("closed={closed} focus={r}"),
                );
            });
            // The other window's entry goes: the list is down to the one row
            // that was not picked.
            app.closed.pop();
            press(app, u32::from(b'H'), CTRL);
        }
        707 => {
            let stack = format!("{:?}", rc_stack(app));
            let only_new = rc_stack(app) == [RC_NEW];
            overlay_eval(app, "recently-closed-reopened-tab-leaves-the-list", RC_JS, move |r| {
                check(
                    "recently-closed-reopened-tab-leaves-the-list",
                    only_new && field(&r, "urls") == RC_NEW,
                    format!("{stack}; {r}"),
                );
            });
            app.closed.push(RC_LAST, 0);
            crate::overlay::refresh(app);
        }
        708 => {
            app.closed.refuse_next = true;
            overlay_click(app, "#h-closed-list li:nth-child(2) button");
        }
        709 => {
            check(
                "recently-closed-a-failed-open-keeps-the-entry-in-place",
                !app.closed.refuse_next
                    && rc_stack(app) == [RC_LAST, RC_NEW]
                    && strip_urls(app) == [RC_KEEP, RC_OLD, RC_STAY]
                    && app.win().overlay.mode == Mode::History,
                format!("{:?}; {}", rc_stack(app), app.win().tabs.to_json()),
            );
            // Another window takes the newest back; the list still shows it.
            app.closed.pop();
            overlay_click(app, "#h-closed-list li:first-child button");
        }
        710 => {
            let kept = rc_stack(app) == [RC_NEW] && strip_urls(app) == [RC_KEEP, RC_OLD, RC_STAY];
            let seen = format!("{:?}; {}", rc_stack(app), app.win().tabs.to_json());
            overlay_eval(app, "recently-closed-a-row-whose-tab-left-opens-nothing", RC_JS, move |r| {
                check(
                    "recently-closed-a-row-whose-tab-left-opens-nothing",
                    kept && field(&r, "urls") == RC_NEW,
                    format!("{seen}; {r}"),
                );
            });
            app.closed.push(RC_LAST, 0);
            crate::overlay::refresh(app);
        }
        711 => overlay_eval(app, "recently-closed-x", RC_FORGET_JS, |r| {
            check(
                "recently-closed-x-is-named-and-arms-first",
                field(&r, "tip") == crate::i18n::t("history.row-forget.tip")
                    && field(&r, "name") == crate::i18n::tf("history.row-forget", &[("name", "httpbin.org")])
                    && field(&r, "first") == "0"
                    && field(&r, "armed") == crate::i18n::t("common.delete-armed")
                    && field(&r, "asked") == crate::i18n::tf("common.delete-armed-label", &[("name", "httpbin.org")]),
                &r,
            );
        }),
        712 => {
            let visit_stays = app.history.list("").0.iter().any(|e| e.u.ends_with("?r=new"));
            let kept = rc_stack(app) == [RC_LAST] && strip_urls(app) == [RC_KEEP, RC_OLD, RC_STAY] && visit_stays;
            let seen = format!("{:?}; visit stays={visit_stays}; {}", rc_stack(app), app.win().tabs.to_json());
            overlay_eval(app, "recently-closed-forget", RC_JS, move |r| {
                check(
                    "recently-closed-forget-drops-only-that-entry",
                    kept && field(&r, "urls") == RC_LAST,
                    format!("{seen}; {r}"),
                );
                check("recently-closed-forget-leaves-the-focus-on-a-row", field(&r, "focus") == RC_LAST, &r);
            });
            crate::overlay::close(app);
            press(app, vk::N, CTRL_SHIFT);
        }
        713 => {
            let Some(p) = private_window(app) else { return };
            app.wins.select(p);
            press(app, u32::from(b'H'), CTRL);
            app.wins.select(WinId::FIRST);
        }
        714 => {
            let Some(p) = private_window(app) else { return };
            eval(private_overlay_view(app), "recently-closed-a-private-window-shows-no-block", RC_JS, |r| {
                check(
                    "recently-closed-a-private-window-shows-no-block",
                    field(&r, "shown") == "false" && field(&r, "rows") == "0" && field(&r, "visits") == "false",
                    &r,
                );
            });
            app.wins.select(p);
            // Its first list (serial 1) and its first row, as a page that lied
            // would ask.
            send_ui(app, "ov-reopen:1:0");
            send_ui(app, "ov-forget:1:0");
            check(
                "recently-closed-a-private-window-reopens-and-forgets-nothing",
                rc_stack(app) == [RC_LAST] && tab_count(app, p) == 1 && tab_count(app, WinId::FIRST) == 3,
                format!("{:?}; {} and {} tabs", rc_stack(app), tab_count(app, p), tab_count(app, WinId::FIRST)),
            );
            app.wins.select(WinId::FIRST);
        }
        // A step of its own: the script above runs in the view this ends.
        715 => {
            let Some(p) = private_window(app) else { return };
            app.wins.select(p);
            press(app, u32::from(b'W'), CTRL);
            app.wins.select(WinId::FIRST);
        }
        716 => crate::settings::open_at(app, None, crate::tabs::Placement::At(1)),
        717 => {
            if let Some(id) = app.win().tabs.settings_tab() {
                app.close_tab(id, true);
            }
            app.flush();
            press(app, u32::from(b'H'), CTRL);
        }
        718 => {
            overlay_eval(app, "recently-closed-settings-row", RC_JS, |r| {
                let name = crate::i18n::tf("history.reopen", &[("name", crate::i18n::t("settings.title"))]);
                check(
                    "recently-closed-the-settings-row-has-its-title",
                    field(&r, "names").split('|').next() == Some(name.as_str()),
                    &r,
                );
            });
            overlay_click(app, "#h-closed-list li:first-child button");
        }
        719 => {
            check(
                "recently-closed-the-settings-tab-reopens-at-its-place",
                strip_urls(app) == [RC_KEEP, crate::url::SETTINGS_URL, RC_OLD, RC_STAY]
                    && active_url(app) == crate::url::SETTINGS_URL
                    && rc_stack(app) == [RC_LAST],
                format!("{:?}; {}", rc_stack(app), app.win().tabs.to_json()),
            );
            if let Some(id) = app.win().tabs.settings_tab() {
                app.close_tab(id, false);
            }
            app.flush();
            press(app, u32::from(b'H'), CTRL);
        }
        720 => overlay_js(
            app,
            "document.getElementById('h-delete-all').click(); document.getElementById('h-yes').click();",
        ),
        721 => {
            let empty = rc_stack(app).is_empty();
            overlay_eval(app, "recently-closed-delete-all-history-empties-it", RC_JS, move |r| {
                check(
                    "recently-closed-delete-all-history-empties-it",
                    empty && field(&r, "shown") == "false" && field(&r, "rows") == "0",
                    format!("stack empty={empty}; {r}"),
                );
            });
            crate::overlay::close(app);
            // Two tabs, as the finale needs.
            if let Some(id) = tab_at(app, RC_OLD) {
                app.close_tab(id, false);
            }
            app.foreground = None;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(suites: &[&Suite]) -> Vec<&'static str> {
        suites.iter().map(|s| s.name).collect()
    }

    fn steps(plan: &Plan) -> Vec<u32> {
        plan.items.iter().map(|(n, _)| *n).collect()
    }

    #[test]
    fn suites_cover_every_step_once_in_order() {
        assert_eq!(DELAYS.len() as u32, FINAL_STEP + 1);
        assert_eq!(SUITES[0].first, 0);
        assert_eq!(SUITES.last().map(|s| s.last), Some(FINAL_STEP));
        for pair in SUITES.windows(2) {
            assert_eq!(pair[0].last + 1, pair[1].first, "{} then {}", pair[0].name, pair[1].name);
        }
        for s in SUITES {
            assert!(s.first <= s.last, "{}", s.name);
            assert!(s.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'), "{}", s.name);
        }
    }

    /// The three are sent as steps but are not: they must not be a step
    /// number, nor each other (`step` tells them apart by value).
    #[test]
    fn the_items_that_are_not_steps_have_numbers_of_their_own() {
        const {
            assert!(ENTER > FINAL_STEP);
            assert!(ENTER != SETTLED && SETTLED != FINISH && ENTER != FINISH);
            // `step` tests `n >= ENTER` first.
            assert!(ENTER < SETTLED && SETTLED < FINISH);
        }
        // `settled` is asked for until its gate opens.
        assert!(gate(SETTLED).is_some());
        assert!(gate(ENTER).is_none() && gate(FINISH).is_none());
        // The start-up reconcile is waited for, not guessed with a delay.
        assert!(gate(SUITES.iter().find(|s| s.name == "extensions").unwrap().first).is_some());
    }

    #[test]
    fn only_the_suites_that_use_the_overlay_have_it_built() {
        let with: Vec<&str> = SUITES.iter().filter(|s| s.needs_overlay).map(|s| s.name).collect();
        assert_eq!(
            with,
            [
                "overlay",
                "policy",
                "extensions",
                "settings",
                "tab-search",
                "language",
                "address-bar",
                "settings-tab",
                "tab-sleep",
                "close-zoom-save",
                "pip-screenshot",
                "reader-view",
                "tab-groups",
                "recently-closed"
            ]
        );
    }

    /// An `ENTER` is due once, after the step before it: a copy of it that
    /// the clock thread sent again after `ANSWER_MAX` finds `LAST_RUN` or the
    /// count of `ENTER`s moved on and does not enter the suite again.
    #[test]
    fn an_enter_is_due_after_the_step_before_it() {
        let plan = plan_for(&parse_suites(Some("tabs,overlay,settings")).unwrap(), true);
        let at = |k| enter_at(&plan.items, k).map(|(due, s)| (due, s.name));
        assert_eq!(at(0), Some((0, "tabs")));
        assert_eq!(at(1), Some((88, "overlay")));
        assert_eq!(at(2), Some((212, "settings")));
        assert_eq!(at(3), None);
        // Nothing to enter in a run from step 0.
        assert!(enter_at(&plan_for(&parse_suites(None).unwrap(), false).items, 0).is_none());
    }

    /// The tab-search steps read the overlay's list through this answer.
    #[test]
    fn the_suggestion_list_answer_is_read_row_by_row() {
        assert_eq!(suggest_rows("list="), []);
        assert_eq!(suggest_rows("<missing>"), []);
        assert_eq!(
            suggest_rows("list=tab https://a.example/?x=1 | hist https://b.example/ | tab https://c.example/"),
            [(true, "https://a.example/?x=1"), (false, "https://b.example/"), (true, "https://c.example/")]
        );
    }

    #[test]
    fn suite_checks_add_up_to_the_expected_checks() {
        assert_eq!(SUITES.iter().map(|s| s.checks).sum::<u32>(), EXPECTED_CHECKS);
    }

    /// The workflow finds the suites and their counts with `sed` on these lines.
    #[test]
    fn each_suite_is_one_line_the_workflow_can_read() {
        let source = include_str!("selftest.rs");
        for s in SUITES {
            let line = format!(
                "    Suite {{ name: \"{}\", first: {}, last: {}, needs_overlay: {}, checks: {} }},",
                s.name, s.first, s.last, s.needs_overlay, s.checks
            );
            assert_eq!(source.lines().filter(|l| *l == line).count(), 1, "{line}");
        }
    }

    #[test]
    fn no_choice_is_today_s_run() {
        let plan = plan_for(&parse_suites(None).unwrap(), false);
        assert_eq!(steps(&plan), (0..=FINAL_STEP).collect::<Vec<_>>());
        assert!(plan.items.iter().all(|(n, wait)| *wait == DELAYS[*n as usize]));
        assert_eq!((plan.expected, plan.chosen), (EXPECTED_CHECKS, None));
    }

    #[test]
    fn suites_that_follow_each_other_run_as_one() {
        let chosen = parse_suites(Some("tabs,page-tools")).unwrap();
        let plan = plan_for(&chosen, true);
        // Entered once, not between them; the run is not at the last step, so it is finished.
        assert_eq!(steps(&plan), [ENTER, SETTLED].into_iter().chain(21..=136).chain([FINISH]).collect::<Vec<_>>());
        assert_eq!(plan.expected, SUITES[1].checks + SUITES[2].checks);
        assert_eq!(plan.chosen, Some(vec!["tabs", "page-tools"]));
    }

    #[test]
    fn a_gap_is_entered_and_the_last_suite_ends_the_run() {
        let plan = plan_for(&parse_suites(Some("recently-closed,navigation")).unwrap(), true);
        let want: Vec<u32> = (0..=20).chain([ENTER, SETTLED]).chain(701..=FINAL_STEP).collect();
        assert_eq!(steps(&plan), want);
        assert_eq!(plan.items.iter().filter(|(n, _)| *n == ENTER).count(), 1);
    }

    #[test]
    fn one_suite_alone_is_entered_unless_it_starts_at_step_0() {
        for s in SUITES {
            let plan = plan_for(&parse_suites(Some(s.name)).unwrap(), true);
            let entered = s.first != 0;
            let (before, after) = (2 * u32::from(entered), u32::from(s.last != FINAL_STEP));
            assert_eq!(steps(&plan).len() as u32, before + s.last - s.first + 1 + after, "{}", s.name);
            assert_eq!(steps(&plan)[before as usize], s.first, "{}", s.name);
            assert_eq!(steps(&plan)[0] == ENTER, entered, "{}", s.name);
            assert_eq!(plan.expected, s.checks, "{}", s.name);
        }
    }

    #[test]
    fn the_names_are_checked_strictly() {
        for bad in
            ["", "tab", "Tabs", "tabs,", ",tabs", "tabs, page-tools", " tabs", "tabs;page-tools", "all", "tabs,tabs"]
        {
            assert!(parse_suites(Some(bad)).is_err(), "{bad:?} was accepted");
        }
        let err = parse_suites(Some("tabs,nope")).unwrap_err();
        assert!(err.contains("\"nope\"") && err.contains("navigation, tabs, page-tools"), "{err}");
        assert!(parse_suites(Some("tabs,tabs")).unwrap_err().contains("twice"));
        let all = SUITES.iter().map(|s| s.name).collect::<Vec<_>>().join(",");
        assert_eq!(names(&parse_suites(Some(&all)).unwrap()), names(&parse_suites(None).unwrap()));
    }

    /// A step with a gate waits for its event, so its delay is only the
    /// settle after it (the `DELAYS` comment lists what stays fixed).
    #[test]
    fn a_gated_step_only_settles_after_its_event() {
        for n in 0..=FINAL_STEP {
            if gate(n).is_some() {
                assert!(DELAYS[n as usize] <= 900, "step {n} has a gate and waits {} ms", DELAYS[n as usize]);
            }
        }
    }

    /// The language steps look for a text a page still has in the other
    /// language: a whole text of the page, not a part of one.
    #[test]
    fn a_text_left_in_the_other_language_is_found() {
        use crate::i18n::Language::{English, Turkish};
        assert_eq!(left_over(&["Back (Alt+Left)", "Geri"], STRIP_KEYS, English, Turkish), ["strip.back.tip"]);
        assert_eq!(left_over(&["Geri (Alt+Sol ok)", "Yeni sekme"], STRIP_KEYS, English, Turkish), Vec::<String>::new());
        assert_eq!(left_over(&["Geri (Alt+Sol ok)"], STRIP_KEYS, Turkish, English), ["strip.back.tip"]);
        let path = r"Enter the full path, for example C:\Users\ad\Downloads.";
        assert!(left_over(&[path], OVERLAY_KEYS, English, Turkish).is_empty(), "a part of a text is not a text");
        assert_eq!(texts_of("a=1;texts=x\u{1}y;z"), ["x", "y;z"]);
    }

    /// A script with no answer is named in the line a gate gives up with, and
    /// two scripts of one name are answered one at a time.
    #[test]
    fn an_unanswered_script_is_named() {
        assert!(answered() && unanswered_note().is_empty());
        eval_started("a-check");
        eval_started("a-check");
        eval_started("b-check");
        assert!(!answered());
        assert_eq!(unanswered_note(), "; unanswered scripts: a-check, a-check, b-check");
        eval_answered("a-check");
        eval_answered("b-check");
        assert_eq!(unanswered_note(), "; unanswered scripts: a-check");
        eval_answered("a-check");
        eval_answered("a-check");
        assert!(answered());
    }

    /// An answer to a question counts only `ANSWER_DELAY` after it came on
    /// screen (step 316): the "Update" of step 317 is that much later.
    #[test]
    fn the_update_answer_waits_out_the_answer_delay() {
        assert!(Duration::from_millis(DELAYS[317]) > crate::policy::ANSWER_DELAY);
    }
}

/// The README's screenshots (`XB_SELFTEST_SHOTS=1`), taken by the self-test
/// build so they show only its local test pages: never a live site, never a
/// real profile. Not a test: it checks nothing, and it is outside `SUITES`
/// and `EXPECTED_CHECKS`. It opens three tabs, the main menu over the new tab
/// page, and captures each webview (strip, page, overlay) in light and then
/// dark, with each one's place in the window, into the self-test folder.
/// `docs/media/make_screenshots.ps1` puts the parts together.
mod shots {
    use super::{active_title, dir, log, send_ui, visible};
    use crate::app::{App, UserEvent};
    use crate::native::Proxy;
    use crate::overlay::Mode;
    use crate::settings::Appearance;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use tao::dpi::LogicalSize;

    /// Its step numbers, after every other number `step` knows.
    pub const FIRST: u32 = 20_000;
    /// The window (logical px).
    const SIZE: LogicalSize<f64> = LogicalSize::new(1000.0, 640.0);
    /// The wait before each step is first asked for (ms): time for what the
    /// step before did to be drawn. After it, the step is asked for again
    /// every `POLL` until what it needs is there (`ready`), for `GIVE_UP` at
    /// most.
    const WAITS: &[u64] = &[
        2500, // 0 size the window, light, the first tab to example.com
        0,    // 1 loaded: a new tab
        500,  // 2 it goes to duckduckgo.com (a local page here)
        0,    // 3 loaded: a new tab, left on the new tab page
        1000, // 4 the main menu
        1500, // 5 shown: capture, light
        1000, // 6 dark, the menu left open (a repaint, nothing reloads)
        2000, // 7 still shown: capture, dark
        1500, // 8 quit
    ];
    const POLL: Duration = Duration::from_millis(250);
    const GIVE_UP: Duration = Duration::from_secs(20);
    /// The steps done so far.
    static DONE: AtomicU32 = AtomicU32::new(0);

    pub fn wanted() -> bool {
        std::env::var_os("XB_SELFTEST_SHOTS").is_some_and(|v| v == "1")
    }

    pub fn start(proxy: Proxy) {
        let _ = std::fs::create_dir_all(dir());
        let _ = std::fs::remove_file(dir().join("selftest.log"));
        // An earlier run's parts must not be put together with this one's.
        for entry in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("shot-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        log("INFO screenshots only (XB_SELFTEST_SHOTS=1): no checks");
        std::thread::spawn(move || {
            let last = WAITS.len() as u32 - 1;
            for (k, wait) in (0u32..).zip(WAITS) {
                std::thread::sleep(Duration::from_millis(*wait));
                let asked = Instant::now();
                while DONE.load(Ordering::SeqCst) <= k {
                    if asked.elapsed() > GIVE_UP {
                        log(&format!("FAIL screenshot step {k} never became ready; quitting"));
                        DONE.store(last, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::Test(FIRST + last));
                        return;
                    }
                    if proxy.send_event(UserEvent::Test(FIRST + k)).is_err() {
                        return;
                    }
                    std::thread::sleep(POLL);
                }
            }
        });
    }

    /// What step `k` needs before it acts.
    fn ready(app: &App, k: u32) -> bool {
        let mode = app.win().overlay.mode;
        match k {
            1 => active_title(app) == "Example Domain",
            3 => active_title(app) == "duckduckgo.com",
            5 | 7 => mode == Mode::Menu && app.win().overlay.view().is_some_and(visible),
            _ => true,
        }
    }

    /// Light or dark at once, as the settings page would set it, but without
    /// opening that page (it closes when the window is not in front, which on
    /// a shared desktop it may not be) and without saving it.
    fn look(app: &mut App, appearance: Appearance) {
        app.settings.value.appearance = appearance;
        crate::settings::apply_appearance(app);
    }

    pub fn step(app: &mut App, n: u32) {
        let k = n - FIRST;
        if DONE.load(Ordering::SeqCst) != k || !ready(app, k) {
            return;
        }
        log(&format!("INFO screenshot step {k}"));
        match k {
            0 => {
                app.win().window.set_inner_size(SIZE);
                look(app, Appearance::Light);
                send_ui(app, "navigate:example.com");
            }
            1 | 3 => send_ui(app, "new"),
            2 => send_ui(app, "navigate:duckduckgo.com"),
            4 => send_ui(app, "menu-toggle"),
            5 => capture(app, "light"),
            6 => look(app, Appearance::Dark),
            7 => capture(app, "dark"),
            _ => {
                log("DONE screenshots");
                app.quit = true;
            }
        }
        DONE.store(k + 1, Ordering::SeqCst);
    }

    /// `shot-<theme>-<part>.png` for the strip, the page and the overlay
    /// (when it shows), and `shot-<theme>.txt`: the window's size, then one
    /// line per part, `<part> <x> <y> <width> <height> <file>`, in physical
    /// pixels and in drawing order.
    fn capture(app: &App, theme: &str) {
        let win = app.win();
        let scale = win.window.scale_factor();
        let size = win.window.inner_size();
        let mut lines = format!("window {} {} {scale}\n", size.width, size.height);
        let mut parts = vec![("ui", &win.ui)];
        parts.extend(app.active_view().map(|v| ("page", v)));
        parts.extend(win.overlay.view().filter(|v| visible(v)).map(|v| ("overlay", v)));
        // A part that cannot be taken is still listed, so the script finds
        // its file missing and refuses to put the picture together.
        for (part, view) in parts {
            let file = format!("shot-{theme}-{part}.png");
            let (x, y, w, h) = match view.bounds() {
                Ok(rect) => {
                    let at = rect.position.to_physical::<i32>(scale);
                    let px = rect.size.to_physical::<u32>(scale);
                    match crate::native::capture_png(view, &dir().join(&file)) {
                        Ok(()) => {}
                        Err(e) => log(&format!("FAIL screenshot part {part} ({theme}) skipped: capture: {e:?}")),
                    }
                    (at.x, at.y, px.width, px.height)
                }
                Err(e) => {
                    log(&format!("FAIL screenshot part {part} ({theme}) skipped: no bounds: {e:?}"));
                    (0, 0, 0, 0)
                }
            };
            lines.push_str(&format!("{part} {x} {y} {w} {h} {file}\n"));
        }
        log(&format!("INFO shot-{theme}.txt:\n{lines}"));
        let _ = std::fs::write(dir().join(format!("shot-{theme}.txt")), lines);
    }
}
