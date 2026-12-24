//! Full-page screenshot (the menu): all of the active page (of its reader view
//! while that is up), not only the part on screen, saved as a screenshot is
//! (`screenshot`).
//!
//! The DevTools protocol draws it (`captureBeyondViewport`): no script is put
//! in the page and it is not scrolled. The calls, in turn: which document is
//! in the view, how large its content is, the picture, how large the content is
//! now, which document is in the view now. If another one is there by then,
//! nothing is saved. The calls go to one webview, so the picture is never
//! another tab's, whichever tab is on top when it is ready.
//!
//! Drawing takes the scrollbar away, so a page whose height follows its width
//! (an image as wide as the window) is another size than when it was measured.
//! The second measurement sees that, and the page is drawn once more.
//!
//! The protocol takes the scrollbars away to draw and leaves them away until
//! the view changes size, so the view is made a pixel shorter and back.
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
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tao::event_loop::EventLoopProxy;
use wry::dpi::PhysicalSize;

/// Longest side of a picture, in its own pixels.
const MAX_SIDE: u32 = 16_384;

/// Most pixels of a picture: at four bytes each, 192 MB while it is drawn.
const MAX_PIXELS: u32 = 48_000_000;

/// Largest PNG taken (bytes), as for a screenshot of what is on screen.
const PNG_MAX: usize = 64 * 1024 * 1024;

/// Longest reply to the capture (bytes of JSON): `PNG_MAX` in base64 and the
/// little around it.
const REPLY_MAX: usize = PNG_MAX / 3 * 4 + 1024;

/// How long the protocol may take before the picture is given up: a page too
/// busy to be drawn may never answer.
const DEADLINE: Duration = Duration::from_secs(20);

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

/// A full-page screenshot the protocol has not answered for yet
/// (`App::full_pages`). One per tab: two captures of a view at once would get
/// in each other's way.
pub struct Pending {
    /// The window asked in, which the events go to.
    win: WinId,
    tab: TabId,
    request: u64,
    folders: DownloadDirs,
    stem: String,
}

#[derive(Debug)]
pub enum Event {
    /// The calls for tab `tab` are over. `shot`: None if there is no picture.
    Answered { tab: TabId, request: u64, shot: Option<Shot> },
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
    // A closed window's events are dropped, so its entries would stay.
    app.full_pages.retain(|p| app.wins.get(p.win).is_some());
    if app.full_pages.iter().any(|p| p.tab == tab) {
        return page_tools::say(app, i18n::t("screenshot.busy"));
    }
    let Ok(bounds) = bounds else {
        return screenshot::on_saved(app, None);
    };
    let size = bounds.size.to_logical::<f64>(scale);
    let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let (proxy, win) = (app.proxy().clone(), app.win_id());
    app.full_pages.push(Pending { win, tab, request, folders, stem: screenshot::new_stem() });
    give_up_later(proxy.clone(), win, request);
    capture(devtools, Size { width: size.width, height: size.height }, scale, move |shot| {
        let _ = proxy.send_event(UserEvent::FullPage(win, Event::Answered { tab, request, shot }));
    });
}

fn give_up_later(proxy: EventLoopProxy<UserEvent>, win: WinId, request: u64) {
    let spawned = std::thread::Builder::new().name("xb-full-page".into()).spawn(move || {
        std::thread::sleep(DEADLINE);
        let _ = proxy.send_event(UserEvent::FullPage(win, Event::Expired { request }));
    });
    if let Err(e) = spawned {
        log!("cannot time the full-page screenshot: {e}");
    }
}

pub fn on_event(app: &mut App, event: Event) {
    match event {
        Event::Answered { tab, request, shot } => {
            // Also for one given up meanwhile: it was drawn all the same.
            restore_scrollbars(app, tab);
            let Some(pending) = remove(app, request) else { return };
            let Some(Shot { reply, cut }) = shot else {
                log!("cannot take the full-page screenshot");
                return screenshot::on_saved(app, None);
            };
            let (proxy, win) = (app.proxy().clone(), app.win_id());
            screenshot::write(proxy, win, pending.folders, pending.stem, cut, move || picture(&reply));
        }
        Event::Expired { request } => {
            if remove(app, request).is_some() {
                log!("cannot take the full-page screenshot: no answer in {} s", DEADLINE.as_secs());
                screenshot::on_saved(app, None);
            }
        }
    }
}

fn remove(app: &mut App, request: u64) -> Option<Pending> {
    let at = app.full_pages.iter().position(|p| p.request == request)?;
    Some(app.full_pages.swap_remove(at))
}

/// Makes tab `id`'s page and reader view a pixel shorter and back.
fn restore_scrollbars(app: &App, id: TabId) {
    for view in [app.view(id), crate::reader::view(app, id)].into_iter().flatten() {
        let Ok(bounds) = view.bounds() else { continue };
        let size = bounds.size.to_physical::<u32>(app.win().window.scale_factor());
        let mut shorter = bounds;
        shorter.size = PhysicalSize::new(size.width, size.height.saturating_sub(1)).into();
        if let Err(e) = view.set_bounds(shorter).and_then(|()| view.set_bounds(bounds)) {
            log!("cannot give the page its scrollbars back: {e}");
        }
    }
}

/// Asks `devtools` for the picture. `view`: the size of the webview; `scale`:
/// a picture's pixels per device-independent one. `done` as `DevTools::call`.
fn capture(devtools: DevTools, view: Size, scale: f64, done: impl FnOnce(Option<Shot>) + 'static) {
    let next = devtools.clone();
    devtools.call("Page.getFrameTree", "{}", move |tree| {
        let Some(before) = tree.as_deref().and_then(document) else { return done(None) };
        let job = Job { devtools: next.clone(), before, view, scale };
        measure(&next, view, scale, move |plan| match plan {
            Some(plan) => job.draw(plan, Draw::First, done),
            None => done(None),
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
    fn draw(self, plan: Plan, which: Draw, done: impl FnOnce(Option<Shot>) + 'static) {
        let Size { width, height } = plan.area;
        let params = json!({
            "format": "png",
            "captureBeyondViewport": true,
            "clip": { "x": 0, "y": 0, "width": width, "height": height, "scale": 1 },
        });
        let devtools = self.devtools.clone();
        devtools.call_up_to(REPLY_MAX, "Page.captureScreenshot", &params.to_string(), move |reply| {
            let Some(reply) = reply else { return done(None) };
            match which {
                Draw::Again => self.finish(reply, plan.cut, done),
                Draw::First => {
                    let devtools = self.devtools.clone();
                    measure(&devtools, self.view, self.scale, move |now| match now {
                        Some(now) if now == plan => self.finish(reply, plan.cut, done),
                        Some(now) => self.draw(now, Draw::Again, done),
                        None => done(None),
                    });
                }
            }
        });
    }

    /// Gives the picture, if the view still has the document that was measured.
    fn finish(self, reply: String, cut: bool, done: impl FnOnce(Option<Shot>) + 'static) {
        self.devtools.call("Page.getFrameTree", "{}", move |tree| {
            let same = tree.as_deref().and_then(document).is_some_and(|after| after == self.before);
            done(same.then_some(Shot { reply, cut }));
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
/// whole PNG with no side over `MAX_SIDE`.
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
        bytes.is_some_and(|b| (1..=MAX_SIDE).contains(&u32::from_be_bytes(b)))
    };
    png.len() <= PNG_MAX && png.starts_with(HEAD) && png.ends_with(END) && side(HEAD.len()) && side(HEAD.len() + 4)
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
