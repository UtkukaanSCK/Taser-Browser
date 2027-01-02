//! The reader view (`docs/v0.6-design.md`, "Reader view"): the active page's
//! article as clean text, in a webview of its own over the page. The page
//! stays as it is underneath; leaving the reader shows it again.
//!
//! What the reader shows is taken from the page by a script (`extract.js`,
//! `native::extract_article`), checked (`article`) and drawn by `reader.html`,
//! which speaks `ReaderCmd` only. Nothing of it is kept or written to disk.

mod article;

pub use article::{Article, MAX_LINKS};

use crate::app::{App, PageEvent, UserEvent, blank_background};
use crate::commands::ReaderCmd;
use crate::tabs::{Placement, TabId};
use crate::{native, page_tools, ui};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use wry::WebView;

const EXTRACTOR: &str = include_str!("reader/extract.js");

/// How long the extraction may take, over all its calls, before the request is
/// given up: a page too busy to answer must not put the reader over whatever
/// the user has moved on to.
const DEADLINE: Duration = Duration::from_secs(5);

/// What a tab's reader view is doing. A tab without one has no entry
/// (`Win::readers`).
pub enum Reader {
    /// The article is being looked for; the answer carries the same number,
    /// so one that was cancelled meanwhile is not taken for a later one.
    Extracting { request: u64 },
    /// The reader's webview is in the page's place. `article`: None for a
    /// page without one.
    Shown { view: WebView, article: Option<Box<Article>> },
}

#[derive(Debug)]
pub enum Event {
    Extracted {
        request: u64,
        article: Option<Box<Article>>,
    },
    /// `DEADLINE` has passed since `request` was made.
    Expired {
        request: u64,
    },
    /// From the reader page (origin-checked and parsed).
    Command(ReaderCmd),
}

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

fn entry(app: &App, id: TabId) -> Option<&Reader> {
    app.win().readers.iter().find(|(t, _)| *t == id).map(|(_, r)| r)
}

/// The reader's webview of tab `id` of the current window, if one is shown.
pub fn view(app: &App, id: TabId) -> Option<&WebView> {
    match entry(app, id)? {
        Reader::Shown { view, .. } => Some(view),
        Reader::Extracting { .. } => None,
    }
}

fn without_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(before, _)| before)
}

/// Whether tab `id` of the current window has a reader view, shown or being
/// made.
pub fn is_open(app: &App, id: TabId) -> bool {
    entry(app, id).is_some()
}

/// Whether the reader view can be opened on tab `id`: a web page that is
/// there, and whose document is the one the address bar names (not one still
/// on its way).
pub fn available(app: &App, id: TabId) -> bool {
    app.view(id).is_some()
        && app.win().tabs.get(id).is_some_and(|t| {
            t.is_web()
                && crate::url::is_web_url(&t.url)
                && !ui::is_ui_url(&t.url)
                && without_fragment(&t.url) == without_fragment(&t.page_url)
        })
}

/// Ctrl+Shift+U and the menu's row: opens the reader view of the active tab,
/// or leaves it (or gives up on the one being made).
pub fn toggle(app: &mut App) {
    let Some(id) = app.win().tabs.active() else { return };
    if is_open(app, id) {
        close(app, id);
    } else {
        open(app, id);
    }
}

fn open(app: &mut App, id: TabId) {
    if !available(app, id) {
        return;
    }
    // The reader is below the strip: fullscreen gives way first.
    if app.win().fullscreen.on() {
        page_tools::leave_fullscreen(app);
    }
    let Some(page) = app.view(id) else { return };
    let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let proxy = app.proxy().clone();
    native::extract_article(page, EXTRACTOR, move |answer| {
        let article = answer.and_then(|a| Article::from_answer(&a)).map(Box::new);
        let _ = proxy.send_event(UserEvent::Reader(id, Event::Extracted { request, article }));
    });
    let proxy = app.proxy().clone();
    std::thread::spawn(move || {
        std::thread::sleep(DEADLINE);
        let _ = proxy.send_event(UserEvent::Reader(id, Event::Expired { request }));
    });
    app.win_mut().readers.push((id, Reader::Extracting { request }));
}

pub fn on_event(app: &mut App, id: TabId, event: Event) {
    match event {
        Event::Extracted { request, article } => on_extracted(app, id, request, article),
        Event::Expired { request } => {
            if awaits(app, id, request) {
                log!("tab {id}: no reader view: the page did not answer in time");
                forget(app, id);
            }
        }
        Event::Command(cmd) => on_command(app, id, cmd),
    }
}

/// Whether tab `id` is still waiting for the answer to `request`.
fn awaits(app: &App, id: TabId, request: u64) -> bool {
    matches!(entry(app, id), Some(Reader::Extracting { request: r }) if *r == request)
}

/// Whether the keyboard is where someone may be typing: the strip (the address
/// bar, with or without suggestions) or an overlay page that holds it.
fn typing(app: &App) -> bool {
    app.win().overlay.mode.owns_keyboard()
        || native::popup_focus(&app.win().window, &app.win().ui) == native::FocusAt::Popup
}

/// `App::present`, with what hangs over the page kept on top: the overlay, an
/// extension's popup and the notice or message line.
fn present(app: &App, id: TabId) {
    app.present(id);
    if app.win().fullscreen.notice_up() {
        page_tools::raise_notice(app);
    } else {
        crate::overlay::raise(app);
        crate::popup::raise(app);
    }
}

fn on_extracted(app: &mut App, id: TabId, request: u64, article: Option<Box<Article>>) {
    if !awaits(app, id, request) {
        return;
    }
    let view = match build(app, id) {
        Ok(view) => view,
        Err(e) => {
            log!("tab {id}: no reader view: {e}");
            forget(app, id);
            return;
        }
    };
    forget(app, id);
    app.win_mut().readers.push((id, Reader::Shown { view, article }));
    if let Some(t) = app.win_mut().tabs.get_mut(id) {
        t.reading = true;
    }
    if let Some(page) = app.view(id) {
        let _ = page.set_visible(false);
    }
    if app.win().tabs.active() != Some(id) && app.on_screen(id) {
        // In the pane beside the active one: nothing of the active tab closes.
        present(app, id);
    } else if app.win().tabs.active() == Some(id) {
        // What hangs over the page closes, as on a tab switch. Not what
        // someone who has moved on is typing into: that keeps the keyboard.
        let typing = typing(app);
        if !typing {
            crate::overlay::close(app);
        }
        crate::popup::close(app, false);
        present(app, id);
        app.win_mut().focus_pending |= !typing;
    }
    app.mark_dirty();
}

/// The reader's webview, hidden, in the in-memory profile `XbReader`.
fn build(app: &mut App, id: TabId) -> wry::Result<WebView> {
    let start = ui::Start {
        bounds: app.content_bounds_of(id),
        background: blank_background(app.win().window.theme()),
        focused: false,
    };
    let proxy = app.proxy().clone();
    let view = ui::build_reader(
        &app.wins.current().window,
        &mut app.context,
        #[cfg(windows)]
        &app.environment,
        &proxy,
        id,
        start,
    )?;
    // What is read, in a private window too, must not reach the disk: a
    // runtime that gives a kept profile instead gets no reader.
    if !native::is_private(&view) {
        return Err(wry::Error::Io(std::io::Error::other("the in-memory profile is not available")));
    }
    crate::settings::give_appearance(&view);
    #[cfg(windows)]
    {
        native::attach_accelerators(&view, crate::win::Origin::Tab(id), &proxy)?;
        native::attach_focus(&view, move || crate::app::UserEvent::ViewFocused(id), &proxy)?;
        native::attach_presses(&view, id, &proxy);
        native::attach_process_failed(&view, crate::win::Origin::Reader(id), &proxy)?;
    }
    Ok(view)
}

/// The reader view's renderer died or hung. It covers the page and can draw
/// nothing more, so it closes and the page is shown again.
pub fn on_failed(app: &mut App, id: TabId) {
    // Not one that is being made meanwhile, which is another view.
    if view(app, id).is_some() {
        log!("tab {id}: the reader view failed and is closed");
        // Nobody asked for this: in a window that is not in front, placing the
        // keyboard could bring that window over the one in use.
        let pending = app.win().focus_pending;
        close(app, id);
        if !app.in_front() {
            app.win_mut().focus_pending = pending;
        }
    }
}

fn on_command(app: &mut App, id: TabId, cmd: ReaderCmd) {
    let Some(Reader::Shown { view, article }) = entry(app, id) else { return };
    let link = |n: usize| article.as_ref().and_then(|a| a.link(n)).map(str::to_string);
    match cmd {
        ReaderCmd::Ready => match serde_json::to_string(article) {
            Ok(json) => {
                let _ = view.evaluate_script(&format!("xbReader.show({json})"));
            }
            Err(e) => log!("tab {id}: the article was not sent: {e}"),
        },
        ReaderCmd::Close => close(app, id),
        ReaderCmd::Link(n) => {
            if let Some(url) = link(n) {
                follow(app, id, url);
            }
        }
        ReaderCmd::LinkTab(n) => {
            if let Some(url) = link(n) {
                // The link stays in the article's container.
                let container = app.container_of(id);
                if let Err(e) = app.open_tab_contained(&url, Placement::OpenedBy(id), false, container) {
                    log!("tab {id}: the link's tab was not opened: {e}");
                }
            }
        }
    }
}

/// Leaves the reader and loads the link `url` in the page. `url` is one
/// `Article` kept: `http` or `https`. The tab's address and spinner are left to
/// the navigation's own events, as for a link clicked in a page: the address
/// bar must not name a site before its page is the one on screen.
fn follow(app: &mut App, id: TabId, url: String) {
    close(app, id);
    let url = crate::privacy::before_load(id, &url);
    if app.view(id).is_some_and(|page| page.load_url(&url).is_ok())
        && let Some(t) = app.win_mut().tabs.get_mut(id)
    {
        t.user_nav_next = true;
    }
}

/// Leaves the reader view of tab `id` and gives the page its place back. The
/// keyboard goes to the page, unless it is in the strip or an overlay page
/// (someone typing an address while the page navigates keeps typing).
pub fn close(app: &mut App, id: TabId) {
    let typing = typing(app);
    if forget(app, id) && app.on_screen(id) {
        present(app, id);
        app.win_mut().focus_pending |= !typing && app.win().tabs.active() == Some(id);
    }
}

/// Drops the reader view of tab `id`, or the one being made, without showing
/// the page: the tab is closing or moving. True if a view was up.
pub fn forget(app: &mut App, id: TabId) -> bool {
    let Some(i) = app.win().readers.iter().position(|(t, _)| *t == id) else { return false };
    let (_, reader) = app.win_mut().readers.remove(i);
    let Reader::Shown { view, .. } = reader else { return false };
    crate::full_page::forget_view(app, id, Some(crate::full_page::Target::Reader));
    let _ = view.set_visible(false);
    if let Some(t) = app.win_mut().tabs.get_mut(id) {
        t.reading = false;
    }
    app.mark_dirty();
    true
}

/// The reader closes when its page stops being the one it was made from: a
/// load, another address (a script's `pushState` too) or an element going
/// fullscreen. Called before the tab takes the event in.
pub fn on_page(app: &mut App, id: TabId, event: &PageEvent) {
    if entry(app, id).is_none() {
        return;
    }
    let leaves = match event {
        PageEvent::Loading(loading) => *loading,
        PageEvent::Rewrite { .. } => true,
        PageEvent::Url(url) => {
            app.win().tabs.get(id).is_some_and(|t| without_fragment(url) != without_fragment(&t.page_url))
        }
        PageEvent::Fullscreen(on) => *on,
        PageEvent::Title(_)
        | PageEvent::History { .. }
        | PageEvent::NewDocument
        | PageEvent::CloseRequested
        | PageEvent::Favicon { .. }
        | PageEvent::Audio { .. }
        | PageEvent::Zoom(_)
        | PageEvent::Navigating { .. }
        | PageEvent::Visited { .. }
        | PageEvent::BlankWritten
        | PageEvent::PermissionAsked
        | PageEvent::SleepRefused
        | PageEvent::SleepCheck(_)
        | PageEvent::ReleaseCheck(_) => false,
    };
    if leaves {
        close(app, id);
    }
}
