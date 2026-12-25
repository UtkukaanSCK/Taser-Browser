//! Full-page screenshot (the menu): all of the active page (of its reader view
//! while that is up), not only the part on screen, saved as a screenshot is
//! (`screenshot`).
//!
//! The DevTools protocol draws it (`captureBeyondViewport`): no script is put
//! in the page and it is not scrolled. The calls, in turn: which document is
//! in the view, how large its content is, the picture, how large the content is
//! now, which document is in the view now. If another one is there by then,
//! nothing is saved. The calls go to one webview, so the picture is never
//! another tab's, whichever tab is on top when it is ready. The engine draws
//! no hidden view, so a tab left meanwhile is hidden only once its picture is
//! ready or given up (`App::hide_stale`).
//!
//! Drawing takes the scrollbar away, so a page whose height follows its width
//! (an image as wide as the window) is another size than when it was measured.
//! The second measurement sees that, and the page is drawn once more.
//!
//! The protocol takes the scrollbars away to draw and leaves them away until
//! the view changes size, so the view is made a pixel shorter and back. One
//! that is not on screen then (another tab on top, a minimized window, the
//! reader view over it) is owed that until it is (`restore_owed`).
//!
//! The answer is the tab's, in whatever window that is by then. The window it
//! was asked in says what became of it, or the tab's if that one has closed.
//! A tab has one capture at a time. One not answered within `DEADLINE` is
//! given up: nothing is saved, and the tab stays busy until the answer comes
//! or the view is gone.
//!
//! The area is bounded: past `MAX_SIDE` pixels the engine draws the page from
//! its top again, and a picture is held in memory several times over. A larger
//! page is cut at the right or the bottom, and the window says so. The replies
//! are outside data: whatever does not read as expected saves nothing.
//!
//! Self-test checks: the `full-page` suite.

use crate::app::{App, UserEvent};
use crate::extensions::base64_decode;
use crate::native::{self, DevTools};
use crate::settings::DownloadDirs;
use crate::tabs::TabId;
use crate::win::WinId;
use crate::{i18n, page_tools, screenshot};
use serde::Deserialize;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::fmt;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tao::event_loop::EventLoopProxy;
use wry::WebView;
use wry::dpi::PhysicalSize;

/// Longest side of a picture, in its own pixels.
const MAX_SIDE: u32 = 16_384;

/// Most pixels of a picture: at four bytes each its bitmap alone is 192 MB,
/// and the PNG and the reply that carries it in base64 are held besides.
const MAX_PIXELS: u32 = 48_000_000;

/// Most pixels taken from a reply: a hundredth over `MAX_PIXELS`, as the
/// engine makes each side a whole number of pixels.
const TAKEN_PIXELS: u64 = MAX_PIXELS as u64 + MAX_PIXELS as u64 / 100;

/// Largest PNG taken (bytes), as for a screenshot of what is on screen.
const PNG_MAX: usize = 64 * 1024 * 1024;

/// Longest reply to the capture (bytes of JSON): `PNG_MAX` in base64 and the
/// little around it.
const REPLY_MAX: usize = PNG_MAX / 3 * 4 + 1024;

/// How long the protocol may take before the picture is given up: a page too
/// busy to be drawn may never answer.
const DEADLINE: Duration = Duration::from_secs(20);

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// Which of a tab's two webviews a picture is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Page,
    Reader,
}

/// Who asked for a picture, and of what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked {
    win: WinId,
    tab: TabId,
    target: Target,
}

/// The full-page screenshots the protocol has not answered for yet
/// (`App::full_pages`), and the views still without their scrollbars. `S`:
/// what it takes to save a picture (the tests need nothing).
pub struct Captures<S = Save> {
    /// One per tab: two captures of a view at once would get in each other's
    /// way.
    pending: Vec<Pending<S>>,
    /// Views to resize when they are next on screen.
    owed: Vec<(TabId, Target)>,
}

pub struct Save {
    folders: DownloadDirs,
    stem: String,
}

struct Pending<S> {
    asked: Asked,
    request: u64,
    state: State,
    save: S,
}

enum State {
    /// Waited for. The calls go on only while this has its owner.
    Running { _owner: Rc<()> },
    /// Given up: the tab stays busy until the late answer.
    Expired,
}

impl<S> Default for Captures<S> {
    fn default() -> Self {
        Self { pending: Vec::new(), owed: Vec::new() }
    }
}

impl<S> Captures<S> {
    fn is_busy(&self, tab: TabId) -> bool {
        self.pending.iter().any(|p| p.asked.tab == tab)
    }

    /// Whether a picture of that tab is still waited for.
    pub fn is_drawing(&self, tab: TabId) -> bool {
        self.pending.iter().any(|p| p.asked.tab == tab && matches!(p.state, State::Running { .. }))
    }

    /// Notes a capture about to be made. The result has an owner for as long
    /// as the picture is wanted.
    fn start(&mut self, asked: Asked, request: u64, save: S) -> Weak<()> {
        let owner = Rc::new(());
        let wanted = Rc::downgrade(&owner);
        self.pending.push(Pending { asked, request, state: State::Running { _owner: owner }, save });
        wanted
    }

    /// Gives up `request`. None if it is over, or was given up before.
    fn expire(&mut self, request: u64) -> Option<Asked> {
        let pending = self.pending.iter_mut().find(|p| p.request == request)?;
        match std::mem::replace(&mut pending.state, State::Expired) {
            State::Running { .. } => Some(pending.asked),
            State::Expired => None,
        }
    }

    /// The answer to `request` is in: the window that asked and what saves the
    /// picture, or None if nothing is to be saved or said.
    fn answered(&mut self, request: u64) -> Option<(WinId, S)> {
        let at = self.pending.iter().position(|p| p.request == request)?;
        let pending = self.pending.swap_remove(at);
        match pending.state {
            State::Running { .. } => Some((pending.asked.win, pending.save)),
            State::Expired => None,
        }
    }

    /// Tab `tab`'s view `target` (None: both) is going away. The window that
    /// asked, if a picture of it was still waited for.
    fn forget(&mut self, tab: TabId, target: Option<Target>) -> Option<WinId> {
        let gone = |t: TabId, of: Target| t == tab && target.is_none_or(|target| target == of);
        self.owed.retain(|(t, of)| !gone(*t, *of));
        let at = self.pending.iter().position(|p| gone(p.asked.tab, p.asked.target))?;
        let pending = self.pending.swap_remove(at);
        matches!(pending.state, State::Running { .. }).then_some(pending.asked.win)
    }

    fn owe(&mut self, tab: TabId, target: Target) {
        if !self.owed.contains(&(tab, target)) {
            self.owed.push((tab, target));
        }
    }

    /// Whether that view is owed a resize, which the caller now gives it.
    fn take_owed(&mut self, tab: TabId, target: Target) -> bool {
        let at = self.owed.iter().position(|owed| *owed == (tab, target));
        at.map(|at| self.owed.swap_remove(at)).is_some()
    }

    #[cfg(feature = "selftest")]
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    #[cfg(feature = "selftest")]
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[derive(Debug)]
pub enum Event {
    /// The calls for tab `tab`'s view `target` are over. `shot`: the picture,
    /// or the step there is none for.
    Answered { tab: TabId, target: Target, request: u64, shot: Result<Shot, &'static str> },
    /// `DEADLINE` has passed since `request` was made.
    Expired { request: u64 },
}

/// The capture's reply, not read yet.
pub struct Shot {
    reply: String,
    cut: bool,
}

/// The reply is a picture of the page: never printed.
impl fmt::Debug for Shot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shot").field("bytes", &self.reply.len()).field("cut", &self.cut).finish()
    }
}

/// A width and a height in device-independent pixels (CSS pixels times the
/// zoom).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Size {
    width: f64,
    height: f64,
}

/// What to capture, from the top left of the page.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    area: Size,
    /// The page is larger than that.
    cut: bool,
}

/// Saves all of what the active tab shows.
pub fn take(app: &mut App) {
    let folders = crate::settings::download_dir_in_effect(app);
    let scale = app.win().window.scale_factor();
    let (Some(tab), Some(view)) = (app.win().tabs.active(), app.shown_page()) else {
        return page_tools::say(app, i18n::t("screenshot.not-a-page"));
    };
    let bounds = view.bounds().map_err(|e| log!("cannot measure the page's view: {e}"));
    let devtools = native::devtools(view);
    let target = in_content_area(app, tab);
    if app.full_pages.is_busy(tab) {
        return page_tools::say(app, i18n::t("screenshot.busy"));
    }
    let Ok(bounds) = bounds else {
        return screenshot::on_saved(app, None);
    };
    let size = bounds.size.to_logical::<f64>(scale);
    let size = Size { width: size.width, height: size.height };
    let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let proxy = app.proxy().clone();
    // Before anything is drawn: with no timer, a page that never answers
    // would keep the tab busy.
    if let Err(e) = give_up_later(proxy.clone(), request) {
        log!("cannot time the full-page screenshot: {e}");
        return screenshot::on_saved(app, None);
    }
    let save = Save { folders, stem: screenshot::new_stem() };
    let wanted = app.full_pages.start(Asked { win: app.win_id(), tab, target }, request, save);
    capture(devtools, wanted, size, scale, move |shot| {
        let _ = proxy.send_event(UserEvent::FullPage(Event::Answered { tab, target, request, shot }));
    });
}

/// Which of tab `tab`'s views the current window has in its content area.
fn in_content_area(app: &App, tab: TabId) -> Target {
    if crate::reader::view(app, tab).is_some() { Target::Reader } else { Target::Page }
}

fn give_up_later(proxy: EventLoopProxy<UserEvent>, request: u64) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("xb-full-page".into())
        .spawn(move || {
            std::thread::sleep(DEADLINE);
            let _ = proxy.send_event(UserEvent::FullPage(Event::Expired { request }));
        })
        .map(drop)
}

pub fn on_event(app: &mut App, event: Event) {
    match event {
        Event::Answered { tab, target, request, shot } => {
            // Also one given up meanwhile: it was drawn all the same.
            owe(app, tab, target);
            let Some((asked, save)) = app.full_pages.answered(request) else { return };
            let Some(home) = app.window_of_tab(tab) else { return };
            let win = window_to_tell(app, asked, home);
            match shot {
                Ok(shot) => write(app, win, save, shot),
                Err(step) => {
                    log!("cannot take the full-page screenshot: {step}");
                    tell_failed(app, win);
                }
            }
        }
        Event::Expired { request } => {
            let Some(Asked { win, tab, target }) = app.full_pages.expire(request) else { return };
            log!("cannot take the full-page screenshot: no answer in {} s", DEADLINE.as_secs());
            owe(app, tab, target);
            if let Some(home) = app.window_of_tab(tab) {
                tell_failed(app, window_to_tell(app, win, home));
            }
        }
    }
}

/// The window that says what became of a picture: the one it was asked in, or
/// if that has closed, `home`, the one the tab is in. Both are private or both
/// are not, as a tab never moves between the two (`App::move_tab`).
fn window_to_tell(app: &App, asked: WinId, home: WinId) -> WinId {
    if app.wins.get(asked).is_some() { asked } else { home }
}

/// Window `win` says there is no picture.
fn tell_failed(app: &App, win: WinId) {
    let _ = app.proxy().send_event(UserEvent::Screenshot(win, None));
}

fn write(app: &App, win: WinId, save: Save, shot: Shot) {
    let Shot { reply, cut } = shot;
    screenshot::write(app.proxy().clone(), win, save.folders, save.stem, cut, move || {
        let png = picture(&reply);
        if png.is_none() {
            log!("cannot take the full-page screenshot: the picture in the reply");
        }
        png
    });
}

/// Tab `tab`'s view `target` (None: both) is going away, or its process has
/// exited: a picture of it is not waited for any more. Called while the tab's
/// window is `win()`.
pub fn forget_view(app: &mut App, tab: TabId, target: Option<Target>) {
    let Some(asked) = app.full_pages.forget(tab, target) else { return };
    log!("cannot take the full-page screenshot: the page's view is gone or has failed");
    tell_failed(app, window_to_tell(app, asked, app.win_id()));
}

/// Notes that tab `tab`'s view `target` is without its scrollbars.
fn owe(app: &mut App, tab: TabId, target: Target) {
    if app.window_of_tab(tab).is_some() {
        app.full_pages.owe(tab, target);
    }
}

/// Gives the current window's shown tab the resize its view is owed, once that
/// view is on screen. `App::flush` calls it after each pass of the event loop.
pub fn restore_owed(app: &mut App) {
    if app.full_pages.owed.is_empty() {
        return;
    }
    let Some(tab) = app.win().tabs.active() else { return };
    if app.win().shown != Some(tab)
        || app.win().window.is_minimized()
        || !app.full_pages.take_owed(tab, in_content_area(app, tab))
    {
        return;
    }
    if let Some(view) = app.shown_view(tab) {
        nudge(view, app.win().window.scale_factor());
    }
}

/// Makes `view` a pixel shorter and back, which gives a page its scrollbars
/// back after a capture.
fn nudge(view: &WebView, scale: f64) {
    let resized = view.bounds().and_then(|bounds| {
        let size = bounds.size.to_physical::<u32>(scale);
        let mut shorter = bounds;
        shorter.size = PhysicalSize::new(size.width, size.height.saturating_sub(1)).into();
        view.set_bounds(shorter).and_then(|()| view.set_bounds(bounds))
    });
    if let Err(e) = resized {
        log!("cannot give the page its scrollbars back: {e}");
    }
}

/// Asks `devtools` for the picture, for as long as `wanted` has an owner.
/// `view`: the size of the webview; `scale`: a picture's pixels per
/// device-independent one. `done` as `DevTools::call`; its error names the
/// step that failed.
fn capture(
    devtools: DevTools,
    wanted: Weak<()>,
    view: Size,
    scale: f64,
    done: impl FnOnce(Result<Shot, &'static str>) + 'static,
) {
    let next = devtools.clone();
    devtools.call("Page.getFrameTree", "{}", move |tree| {
        let Some(before) = tree.as_deref().and_then(document) else {
            return done(Err("which document is in the view"));
        };
        let job = Job { devtools: next.clone(), wanted, before, view, scale };
        measure(&next, view, scale, move |plan| match plan {
            Some(plan) => job.draw(plan, Draw::First, done),
            None => done(Err("the size of the page")),
        });
    });
}

/// Asks for the content's size and plans the picture of it.
fn measure(devtools: &DevTools, view: Size, scale: f64, then: impl FnOnce(Option<Plan>) + 'static) {
    devtools.call("Page.getLayoutMetrics", "{}", move |reply| {
        then(reply.as_deref().and_then(content).and_then(|content| plan(content, view, scale)));
    });
}

/// What the calls after the first measurement need.
struct Job {
    devtools: DevTools,
    /// Has no owner once the picture is given up or its view is gone.
    wanted: Weak<()>,
    /// The document measured (`document`).
    before: String,
    view: Size,
    scale: f64,
}

/// Which drawing of a page this is: there is one more at most, so a page that
/// keeps changing its size is still saved.
#[derive(Clone, Copy)]
enum Draw {
    First,
    Again,
}

impl Job {
    fn draw(self, plan: Plan, which: Draw, done: impl FnOnce(Result<Shot, &'static str>) + 'static) {
        if self.wanted.strong_count() == 0 {
            return done(Err("not wanted any more"));
        }
        let Size { width, height } = plan.area;
        let params = json!({
            "format": "png",
            "captureBeyondViewport": true,
            "clip": { "x": 0, "y": 0, "width": width, "height": height, "scale": 1 },
        });
        let devtools = self.devtools.clone();
        devtools.call_up_to(REPLY_MAX, "Page.captureScreenshot", &params.to_string(), move |reply| {
            let Some(reply) = reply else { return done(Err("the drawing")) };
            match which {
                Draw::Again => self.finish(reply, plan.cut, done),
                Draw::First => {
                    let devtools = self.devtools.clone();
                    measure(&devtools, self.view, self.scale, move |now| match now {
                        Some(now) if now == plan => self.finish(reply, plan.cut, done),
                        Some(now) => self.draw(now, Draw::Again, done),
                        None => done(Err("the size of the page, after the drawing")),
                    });
                }
            }
        });
    }

    /// Gives the picture, if the view still has the document that was measured.
    fn finish(self, reply: String, cut: bool, done: impl FnOnce(Result<Shot, &'static str>) + 'static) {
        self.devtools.call("Page.getFrameTree", "{}", move |tree| {
            done(match tree.as_deref().and_then(document) {
                Some(after) if after == self.before => Ok(Shot { reply, cut }),
                Some(_) => Err("another document is in the view"),
                None => Err("which document is in the view, after the drawing"),
            });
        });
    }
}

/// Which document the view has, from a `Page.getFrameTree` reply: another
/// navigation gives another one (a `pushState` or a `#fragment` does not).
fn document(reply: &str) -> Option<String> {
    let tree: Value = serde_json::from_str(reply).ok()?;
    let loader = tree.pointer("/frameTree/frame/loaderId")?.as_str()?;
    (!loader.is_empty()).then(|| loader.to_owned())
}

/// The size of the page's content, from a `Page.getLayoutMetrics` reply.
fn content(reply: &str) -> Option<Size> {
    let metrics: Value = serde_json::from_str(reply).ok()?;
    let number = |at: &str| metrics.pointer(at)?.as_f64().filter(|n| n.is_finite() && *n >= 0.0);
    // Far past what the engine's own zoom goes to.
    let zoom = number("/cssVisualViewport/zoom").filter(|z| (0.1..=10.0).contains(z))?;
    let width = number("/cssContentSize/width")? * zoom;
    let height = number("/cssContentSize/height")? * zoom;
    Some(Size { width, height })
}

/// The area for a page of `content` in a webview of `view`, within the limits
/// of a picture that has `scale` pixels per device-independent one.
fn plan(content: Size, view: Size, scale: f64) -> Option<Plan> {
    // The scrollbars are away while it is drawn, so the page is laid out as
    // wide as its view at least, scrollbar and all.
    let page = Size { width: content.width.max(view.width), height: content.height.max(view.height) };
    let side = (f64::from(MAX_SIDE) / scale).floor();
    let width = page.width.min(side);
    let rows = (f64::from(MAX_PIXELS) / (width * scale * scale)).floor();
    let height = page.height.min(side).min(rows);
    let area = Size { width, height };
    (width >= 1.0 && height >= 1.0).then_some(Plan { area, cut: width < page.width || height < page.height })
}

/// The PNG in the capture's reply, `{"data": base64}`: None unless it is a
/// whole PNG with no side over `MAX_SIDE` and no more than `TAKEN_PIXELS`.
fn picture(reply: &str) -> Option<Vec<u8>> {
    #[derive(Deserialize)]
    struct Reply<'a> {
        #[serde(borrow)]
        data: Cow<'a, str>,
    }
    let reply: Reply = serde_json::from_str(reply).ok()?;
    base64_decode(&reply.data).filter(|png| sound(png))
}

fn sound(png: &[u8]) -> bool {
    /// The signature and the start of the header chunk.
    const HEAD: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR";
    /// The last chunk.
    const END: &[u8] = b"\0\0\0\0IEND\xae\x42\x60\x82";
    let side = |at: usize| {
        let bytes = png.get(at..at + 4).and_then(|b| <[u8; 4]>::try_from(b).ok());
        bytes.map(u32::from_be_bytes).filter(|n| (1..=MAX_SIDE).contains(n))
    };
    let (Some(width), Some(height)) = (side(HEAD.len()), side(HEAD.len() + 4)) else { return false };
    png.len() <= PNG_MAX
        && png.starts_with(HEAD)
        && png.ends_with(END)
        && u64::from(width) * u64::from(height) <= TAKEN_PIXELS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::TabIds;

    const VIEW: Size = Size { width: 1200.0, height: 724.0 };

    fn size(width: f64, height: f64) -> Size {
        Size { width, height }
    }

    fn whole(width: f64, height: f64) -> Option<Plan> {
        Some(Plan { area: size(width, height), cut: false })
    }

    fn cut(width: f64, height: f64) -> Option<Plan> {
        Some(Plan { area: size(width, height), cut: true })
    }

    #[test]
    fn takes_the_whole_page_as_wide_as_its_view() {
        // 1185: the view less its scrollbar, which is away while drawing.
        assert_eq!(plan(size(1185.0, 3924.0), VIEW, 1.0), whole(1200.0, 3924.0));
        assert_eq!(plan(size(3000.0, 500.0), VIEW, 1.0), whole(3000.0, 724.0));
        assert_eq!(plan(size(0.0, 0.0), VIEW, 1.0), whole(1200.0, 724.0));
    }

    #[test]
    fn cuts_at_the_longest_side_the_engine_draws() {
        assert_eq!(plan(size(1200.0, 16384.0), VIEW, 1.0), whole(1200.0, 16384.0));
        assert_eq!(plan(size(1200.0, 16385.0), VIEW, 1.0), cut(1200.0, 16384.0));
        // In the picture's own pixels, at a display scale of 150 % too.
        assert_eq!(plan(size(1200.0, 20_000.0), VIEW, 1.5), cut(1200.0, 10_922.0));
    }

    #[test]
    fn cuts_at_the_most_pixels() {
        assert_eq!(plan(size(4000.0, 16_000.0), VIEW, 1.0), cut(4000.0, 12_000.0));
        assert_eq!(plan(size(2000.0, 16_000.0), VIEW, 2.0), cut(2000.0, 6000.0));
        assert_eq!(plan(size(1e300, 1e300), VIEW, 1.0), cut(16_384.0, 2929.0));
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0, 5.0] {
            let area = plan(size(1e9, 1e9), VIEW, scale).unwrap().area;
            let (w, h) = ((area.width * scale).round(), (area.height * scale).round());
            assert!(w <= f64::from(MAX_SIDE) && h <= f64::from(MAX_SIDE), "{w}x{h} at {scale}");
            assert!(w * h <= f64::from(MAX_PIXELS) * 1.001, "{w}x{h} at {scale}");
        }
    }

    #[test]
    fn a_view_of_no_size_has_no_picture() {
        assert_eq!(plan(size(0.0, 0.0), size(0.0, 0.0), 1.0), None);
        assert_eq!(plan(size(0.0, 0.0), size(f64::NAN, f64::NAN), 1.0), None);
    }

    #[test]
    fn reads_the_content_size_at_the_zoom() {
        let metrics = r#"{"cssContentSize":{"x":0,"y":0,"width":790,"height":1682},
            "cssVisualViewport":{"zoom":1.5}}"#;
        assert_eq!(content(metrics), Some(size(1185.0, 2523.0)));
    }

    #[test]
    fn hostile_metrics_are_not_taken() {
        let metrics = |w: &str, h: &str, zoom: &str| {
            format!(r#"{{"cssContentSize":{{"width":{w},"height":{h}}},"cssVisualViewport":{{"zoom":{zoom}}}}}"#)
        };
        assert!(content(&metrics("10", "10", "1")).is_some());
        for (w, h, zoom) in [
            ("-1", "10", "1"),
            ("10", "-1", "1"),
            ("\"10\"", "10", "1"),
            ("10", "null", "1"),
            ("1e400", "10", "1"),
            ("10", "10", "0"),
            ("10", "10", "1000"),
        ] {
            assert_eq!(content(&metrics(w, h, zoom)), None, "{w} {h} {zoom}");
        }
        for reply in ["", "{}", "[]", "null", r#"{"cssContentSize":{"width":1,"height":1}}"#] {
            assert_eq!(content(reply), None, "{reply}");
        }
    }

    #[test]
    fn knows_the_document_by_its_loader() {
        let tree = r#"{"frameTree":{"frame":{"id":"F","loaderId":"L","url":"https://example.net/"}}}"#;
        assert_eq!(document(tree).as_deref(), Some("L"));
        for reply in
            ["", "{}", r#"{"frameTree":{"frame":{"loaderId":""}}}"#, r#"{"frameTree":{"frame":{"loaderId":1}}}"#]
        {
            assert_eq!(document(reply), None, "{reply}");
        }
    }

    /// The bytes `sound` looks at, of a PNG of `width` by `height`.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(width.to_be_bytes());
        png.extend(height.to_be_bytes());
        png.extend(b"\x08\x02\0\0\0\0\0\0\0");
        png.extend(b"\0\0\0\0IEND\xae\x42\x60\x82");
        png
    }

    fn base64(bytes: &[u8]) -> String {
        const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
            for i in 0..=chunk.len() {
                out.push(DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        out
    }

    #[test]
    fn takes_a_whole_png_from_the_reply() {
        let shot = png(1200, MAX_SIDE);
        let reply = format!(r#"{{"data":"{}"}}"#, base64(&shot));
        assert_eq!(picture(&reply), Some(shot.clone()));
        // An escaped slash, as JSON allows.
        assert_eq!(picture(&reply.replace('/', "\\/")), Some(shot));
    }

    #[test]
    fn a_reply_that_is_not_a_picture_saves_nothing() {
        let shot = png(1200, 724);
        let of = |bytes: &[u8]| format!(r#"{{"data":"{}"}}"#, base64(bytes));
        for reply in [
            String::new(),
            "{}".into(),
            r#"{"data":1}"#.into(),
            r#"{"data":null}"#.into(),
            r#"{"data":""}"#.into(),
            r#"{"data":"not base64!"}"#.into(),
            of(b"GIF89a"),
            of(&shot[..shot.len() - 1]),
            of(&shot[..20]),
            of(&png(0, 724)),
            of(&png(1200, 0)),
            of(&png(MAX_SIDE + 1, 724)),
            of(&png(1200, u32::MAX)),
        ] {
            assert_eq!(picture(&reply), None, "{reply}");
        }
    }

    #[test]
    fn a_picture_of_far_more_than_the_most_pixels_saves_nothing() {
        let taken = |width, height| picture(&format!(r#"{{"data":"{}"}}"#, base64(&png(width, height)))).is_some();
        // The largest a plan gives, and what rounding each side may add.
        assert!(taken(MAX_SIDE, 2929));
        assert!(taken(8000, 6060));
        assert!(!taken(8000, 6061));
        assert!(!taken(MAX_SIDE, MAX_SIDE));
    }

    const PAGE: Option<Target> = Some(Target::Page);
    const READER: Option<Target> = Some(Target::Reader);

    fn asked(tab: TabId) -> Asked {
        Asked { win: WinId::FIRST, tab, target: Target::Page }
    }

    #[test]
    fn a_tab_is_busy_until_the_answer() {
        let mut ids = TabIds::default();
        let (tab, other) = (ids.next(), ids.next());
        let mut captures = Captures::default();
        let wanted = captures.start(asked(tab), 1, "a.png");
        assert!(captures.is_busy(tab) && !captures.is_busy(other));
        assert_eq!(wanted.strong_count(), 1);
        assert_eq!(captures.answered(2), None);
        assert_eq!(captures.answered(1), Some((WinId::FIRST, "a.png")));
        assert!(!captures.is_busy(tab));
        assert_eq!(captures.answered(1), None);
    }

    #[test]
    fn one_given_up_keeps_the_tab_busy_and_saves_nothing() {
        let tab = TabIds::default().next();
        let mut captures = Captures::default();
        let wanted = captures.start(asked(tab), 1, ());
        assert!(captures.is_drawing(tab));
        assert_eq!(captures.expire(1), Some(asked(tab)));
        // No further drawing, but no second capture over the first either.
        assert_eq!(wanted.strong_count(), 0);
        assert!(!captures.is_drawing(tab));
        assert!(captures.is_busy(tab));
        assert_eq!(captures.expire(1), None);
        assert_eq!(captures.answered(1), None);
        assert!(!captures.is_busy(tab));
        assert_eq!(captures.expire(1), None);
    }

    #[test]
    fn a_view_that_goes_ends_its_capture() {
        let tab = TabIds::default().next();
        let mut captures = Captures::default();
        let wanted = captures.start(asked(tab), 1, ());
        assert_eq!(captures.forget(tab, READER), None);
        assert!(captures.is_busy(tab));
        assert_eq!(captures.forget(tab, PAGE), Some(WinId::FIRST));
        assert!(!captures.is_busy(tab));
        assert_eq!(wanted.strong_count(), 0);
        assert_eq!(captures.answered(1), None);
        // One given up was said then: it goes without a word.
        captures.start(asked(tab), 2, ());
        captures.expire(2);
        assert_eq!(captures.forget(tab, None), None);
        assert!(!captures.is_busy(tab));
    }

    #[test]
    fn a_view_is_owed_one_resize_until_it_is_gone() {
        let mut ids = TabIds::default();
        let (tab, other) = (ids.next(), ids.next());
        let mut captures = Captures::<()>::default();
        captures.owe(tab, Target::Page);
        captures.owe(tab, Target::Page);
        assert!(!captures.take_owed(tab, Target::Reader));
        assert!(!captures.take_owed(other, Target::Page));
        assert!(captures.take_owed(tab, Target::Page));
        assert!(!captures.take_owed(tab, Target::Page));
        captures.owe(tab, Target::Page);
        captures.owe(tab, Target::Reader);
        captures.owe(other, Target::Page);
        captures.forget(tab, READER);
        assert!(!captures.take_owed(tab, Target::Reader));
        captures.forget(tab, None);
        assert!(!captures.take_owed(tab, Target::Page));
        assert!(captures.take_owed(other, Target::Page));
    }
}
