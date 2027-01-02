//! Temporary probe: opens many real sites with real extensions and looks for
//! a page that stops answering, and for what it was running.

use crate::app::{App, UserEvent};
use crate::tabs::{Placement, TabId};
use std::cell::RefCell;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wry::WebViewExtWindows;

const MAX_TABS: usize = 6;

fn var(name: &str) -> String {
    std::env::var(name).unwrap_or_default()
}

fn out(line: &str) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let at = START.get_or_init(Instant::now).elapsed().as_secs_f64();
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(var("XB_PROBE_LOG")) {
        let _ = writeln!(f, "+{at:.1}s {line}");
    }
}

#[derive(Default)]
struct Probe {
    phase: u32,
    at: Option<Instant>,
    last: Option<Instant>,
    ext: Vec<String>,
    sites: Vec<String>,
    n: usize,
    tabs: Vec<TabId>,
    tab: TabId,
    answer: Arc<Mutex<Option<String>>>,
    waited: u32,
    bad: u32,
}

thread_local! { static P: RefCell<Probe> = RefCell::default(); }

pub fn start(proxy: crate::native::Proxy) {
    if var("XB_PROBE_LOG").is_empty() {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(var("XB_PROBE_WAIT").parse().unwrap_or(8000)));
        while proxy.send_event(UserEvent::SiteProbe).is_ok() {
            std::thread::sleep(Duration::from_millis(50));
        }
    });
}

pub fn tick(app: &mut App) {
    let mut p = P.with_borrow_mut(std::mem::take);
    run(app, &mut p);
    P.set(p);
}

fn press(app: &App, id: TabId) {
    let Some(v) = app.view(id) else { return };
    for kind in ["mouseMoved", "mousePressed", "mouseReleased"] {
        let button = if kind == "mouseMoved" { "none" } else { "left" };
        let at = format!(r#"{{"type":"{kind}","x":3,"y":300,"button":"{button}","clickCount":1}}"#);
        crate::native::devtools(v).call("Input.dispatchMouseEvent", &at, |_| {});
    }
}

/// Lets `Debugger.pause` say later what a busy page runs.
fn watch(app: &App, id: TabId) {
    let Some(v) = app.view(id) else { return };
    let w = v.webview();
    // SAFETY: UI thread, owned interfaces and handlers.
    unsafe {
        let Ok(r) = w.GetDevToolsProtocolEventReceiver(&windows::core::HSTRING::from("Debugger.paused")) else {
            return;
        };
        let mut token = 0;
        let view = w.clone();
        let _ = r.add_DevToolsProtocolEventReceived(
            &webview2_com::DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut json = windows::core::PWSTR::null();
                    args.ParameterObjectAsJson(&mut json)?;
                    let v: serde_json::Value =
                        serde_json::from_str(&webview2_com::take_pwstr(json)).unwrap_or_default();
                    let frames = v["callFrames"].as_array().cloned().unwrap_or_default();
                    let text: Vec<String> = frames
                        .iter()
                        .take(14)
                        .map(|f| {
                            let url = f["url"].as_str().unwrap_or("");
                            let url: String = url.chars().take(110).collect();
                            format!(
                                "{}@{url}:{}:{}",
                                f["functionName"], f["location"]["lineNumber"], f["location"]["columnNumber"]
                            )
                        })
                        .collect();
                    out(&format!("PAUSED reason {} in {}", v["reason"], text.join(" < ")));
                }
                crate::native::DevTools::from(view.clone()).call("Debugger.resume", "{}", |_| {});
                Ok(())
            })),
            &mut token,
        );
    }
    crate::native::devtools(v).call("Debugger.enable", "{}", |_| {});
}

fn run(app: &mut App, p: &mut Probe) {
    let now = Instant::now();
    if let Some(gap) = p.last.map(|l| now.duration_since(l)).filter(|g| *g > Duration::from_millis(900)) {
        out(&format!("UI THREAD STOOD {} ms (phase {}, {:?})", gap.as_millis(), p.phase, p.sites.get(p.n)));
    }
    p.last = Some(now);
    let since = p.at.map_or(Duration::ZERO, |t| now.duration_since(t));
    let secs = Duration::from_secs;
    match p.phase {
        0 => {
            p.ext = var("XB_PROBE_EXT").split_whitespace().rev().map(str::to_owned).collect();
            p.sites = var("XB_PROBE_SITES").split_whitespace().map(str::to_owned).collect();
            p.phase = if p.ext.is_empty() { 3 } else { 1 };
            p.at = Some(now);
        }
        1 if crate::webstore::idle(app) => match p.ext.pop() {
            Some(id) => crate::webstore::install_from_store(app, &id, false),
            None => {
                p.phase = 2;
                p.at = Some(now);
            }
        },
        1 if since > secs(240) => {
            out("extensions did not settle");
            p.phase = 2;
        }
        2 if since > secs(8) => {
            for e in app.extensions.list() {
                out(&format!("extension {} {}", e.name, e.enabled));
            }
            p.phase = 3;
        }
        3 => {
            let Some(site) = p.sites.get(p.n).cloned() else {
                out(&format!("DONE bad={} of {}", p.bad, p.n));
                p.phase = 99;
                app.quit = true;
                return;
            };
            let url = if site.contains("://") { site } else { format!("https://{site}/") };
            // The list holds each site several times: the tabs before it, on the
            // same site, are asleep by then.
            if var("XB_PROBE_FLOW") == "asleep" && !p.tabs.is_empty() && since < secs(5) {
                if app.win().tabs.active() == Some(p.tab) {
                    app.handle(UserEvent::Ui(crate::win::WinId::FIRST, crate::commands::UiCommand::NewTab));
                    p.at = Some(now);
                }
                return;
            }
            if var("XB_PROBE_FLOW") == "asleep" {
                let rest: Vec<_> = app.win().tabs.iter().map(|t| format!("{:?}", t.rest)).collect();
                out(&format!("tabs: {}", rest.join(", ").chars().take(200).collect::<String>()));
            }
            // Quiet spells, in which the extensions' workers end.
            if var("XB_PROBE_FLOW") == "long" && p.n % 5 == 4 && since < secs(50) {
                return;
            }
            if matches!(var("XB_PROBE_FLOW").as_str(), "typed" | "long") {
                if p.n % 4 != 3 || p.tabs.is_empty() {
                    app.handle(UserEvent::Ui(crate::win::WinId::FIRST, crate::commands::UiCommand::NewTab));
                    if let Some(id) = app.win().tabs.active() {
                        p.tab = id;
                        p.tabs.push(id);
                        if var("XB_PROBE_STACK") == "1" {
                            watch(app, id);
                        }
                    }
                }
                p.phase = 30;
                p.at = Some(now);
                return;
            }
            // Every third goes on in the tab in front, as a typed address does.
            if p.n % 3 == 2 && !p.tabs.is_empty() {
                p.tab = *p.tabs.last().unwrap();
                app.activate(p.tab);
                if let Some(v) = app.view(p.tab) {
                    let _ = v.load_url(&url);
                }
            } else if let Ok(id) = app.open_tab(&url, Placement::End, true) {
                p.tab = id;
                p.tabs.push(id);
                if var("XB_PROBE_STACK") == "1" {
                    watch(app, id);
                }
            }
            p.phase = 4;
            p.at = Some(now);
        }
        30 if since > Duration::from_millis([60, 400, 1300, 200][p.n % 4]) => {
            let site = p.sites[p.n].clone();
            let url = format!("https://{site}/");
            app.handle(UserEvent::Ui(crate::win::WinId::FIRST, crate::commands::UiCommand::Navigate(url)));
            p.phase = 4;
            p.at = Some(now);
        }
        // While it loads and right after.
        4 if since > Duration::from_millis(2500) => {
            press(app, p.tab);
            p.phase = 5;
        }
        5 if since > Duration::from_millis(4500) => {
            *p.answer.lock().unwrap() = None;
            press(app, p.tab);
            let into = p.answer.clone();
            if let Some(v) = app.view(p.tab) {
                let _ = v.evaluate_script_with_callback(
                    "document.readyState+' '+location.host+' '+document.title.slice(0,40)",
                    move |r| {
                        *into.lock().unwrap() = Some(r);
                    },
                );
            }
            p.waited = 0;
            p.phase = 6;
            p.at = Some(now);
        }
        6 => {
            let said = p.answer.lock().unwrap().clone();
            if let Some(said) = said {
                let took = since.as_millis();
                // Still the blank page: the navigation stands.
                if said.contains("complete  ") && p.waited < 6 {
                    if since > secs(2 + 4 * u64::from(p.waited)) {
                        out(&format!("STALLED {} after {took} ms: {said}", p.sites[p.n]));
                        p.waited += 1;
                        *p.answer.lock().unwrap() = None;
                        let into = p.answer.clone();
                        if let Some(v) = app.view(p.tab) {
                            let _ = v.evaluate_script_with_callback(
                                "document.readyState+' '+location.host+' '+document.title.slice(0,40)",
                                move |r| {
                                    *into.lock().unwrap() = Some(r);
                                },
                            );
                        }
                    }
                    return;
                }
                out(&format!("{} {} ms {} {said}", if took > 2500 { "SLOW" } else { "ok" }, took, p.sites[p.n]));
                next(app, p);
            } else if since > secs(3 + 5 * u64::from(p.waited)) {
                if p.waited == 0 || p.waited == 5 {
                    let _ = std::process::Command::new("powershell")
                        .args(["-NoProfile", "-File", &var("XB_PROBE_SNAP"), &format!("{}-{}", p.n, p.waited)])
                        .spawn();
                    out(&format!("NO ANSWER {} (hung by WebView2: {})", p.sites[p.n], app.policy.is_hung(p.tab)));
                }
                if let Some(v) = app.view(p.tab) {
                    crate::native::devtools(v).call("Debugger.pause", "{}", |_| {});
                }
                p.waited += 1;
                if p.waited > 8 {
                    p.bad += 1;
                    out(&format!("FROZEN {} (hung by WebView2: {})", p.sites[p.n], app.policy.is_hung(p.tab)));
                    let id = p.tab;
                    p.tabs.retain(|t| *t != id);
                    if let Some(v) = app.view(id) {
                        crate::native::end_page(v);
                    }
                    app.close_tab(id, true);
                    next(app, p);
                }
            }
        }
        _ => {}
    }
}

fn next(app: &mut App, p: &mut Probe) {
    p.n += 1;
    p.phase = 3;
    while p.tabs.len() > MAX_TABS {
        let id = p.tabs.remove(0);
        app.close_tab(id, true);
    }
}
