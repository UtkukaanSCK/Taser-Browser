//! Picture in picture (Ctrl+Shift+Y and the menu): the active page's main
//! video goes into the system's picture-in-picture window, or comes out.
//!
//! A script does the work, in a script world of Taser's own
//! (`native::devtools`), where the page cannot replace what it calls. It is
//! run without a user gesture first, to leave, or to see whether there is a
//! video to take; only then with one, which `requestPictureInPicture` needs,
//! so a page where the first run finds nothing to do is not handed one. A page
//! that changes between the two runs (sets `disablePictureInPicture`, removes
//! the video or resets its source) is still handed one and can keep it. The
//! answer comes from the page's renderer: it is read into `Outcome` and
//! nothing else.
//!
//! A video in a frame of another origin is out of reach (the script is not let
//! into its document), and so is leaving a picture-in-picture window that such
//! a frame or another tab opened (the window has its own close button).

use crate::app::{App, UserEvent};
use crate::i18n;
use crate::native::{self, DevTools};
use crate::page_tools;
use serde_json::{Value, json};

/// A function of `enter`. It looks through the document, the documents of
/// same-origin frames and open shadow trees. With a video in picture in picture
/// it leaves; else it takes the playing one over a paused one, and of those
/// the one with most of itself on screen. A video that asks not to be taken
/// (`disablePictureInPicture`), or whose document is not allowed it
/// (`Permissions-Policy`), is left alone: a run with a gesture would be refused
/// before using it, and the page would keep it. Only frames large enough to
/// hold a player count as the reason for finding none.
const SCRIPT: &str = r"(enter) => {
  const roots = [document];
  const videos = [];
  let framed = false;
  let budget = 50000;
  for (let i = 0; i < roots.length && budget > 0; i++) {
    const root = roots[i];
    const walker = (root.ownerDocument || root).createTreeWalker(root, NodeFilter.SHOW_ELEMENT);
    for (let el = walker.nextNode(); el && budget > 0; el = walker.nextNode(), budget--) {
      if (el.shadowRoot) roots.push(el.shadowRoot);
      if (el.localName === 'video') {
        videos.push(el);
      } else if (el.localName === 'iframe' || el.localName === 'frame') {
        const inner = el.contentDocument;
        const box = el.getBoundingClientRect();
        if (inner) roots.push(inner);
        else if (box.width >= 200 && box.height >= 100) framed = true;
      }
    }
  }
  for (const root of roots) {
    if (root.pictureInPictureElement) {
      return (root.ownerDocument || root).exitPictureInPicture().then(() => 'left');
    }
  }
  let best = null;
  let bestPlaying = false;
  let bestSeen = -1;
  let disabled = false;
  let waiting = false;
  for (const video of videos) {
    if (video.readyState === 0) { waiting = true; continue; }
    if (!video.videoWidth) continue;
    if (video.disablePictureInPicture || !video.ownerDocument.pictureInPictureEnabled) { disabled = true; continue; }
    const box = video.getBoundingClientRect();
    const view = video.ownerDocument.defaultView;
    const width = view ? Math.min(box.right, view.innerWidth) - Math.max(box.left, 0) : 0;
    const height = view ? Math.min(box.bottom, view.innerHeight) - Math.max(box.top, 0) : 0;
    const seen = Math.max(width, 0) * Math.max(height, 0);
    const playing = !video.paused && !video.ended;
    if (!best || (playing && !bestPlaying) || (playing === bestPlaying && seen > bestSeen)) {
      best = video;
      bestPlaying = playing;
      bestSeen = seen;
    }
  }
  if (!best) return disabled ? 'disabled' : waiting ? 'not-ready' : framed ? 'framed' : 'none';
  if (!enter) return 'ready';
  return best.requestPictureInPicture().then(() => 'entered');
}";

/// How one press of the shortcut ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Entered,
    Left,
    NoVideo,
    /// No video in the page's own origin, but a frame of another one is there.
    Framed,
    /// The video asks not to be taken, or its document is not allowed it.
    Disabled,
    /// The video has loaded nothing yet.
    NotReady,
    Failed,
}

/// What one run of `SCRIPT` answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// There is a video to take; a run with a gesture takes it.
    Ready,
    Done(Outcome),
}

/// The active page's video into picture in picture, or out of it.
pub fn toggle(app: &mut App) {
    let Some(view) = app.active_page_view() else { return page_tools::say(app, i18n::t("pip.no-video")) };
    let devtools = native::devtools(view);
    let (proxy, win) = (app.proxy().clone(), app.win_id());
    run(devtools, move |outcome| {
        let _ = proxy.send_event(UserEvent::Pip(win, outcome));
    });
}

/// Tells the user why nothing happened; a video that moved says it itself.
pub fn on_outcome(app: &mut App, outcome: Outcome) {
    let text = match outcome {
        Outcome::Entered | Outcome::Left => return,
        Outcome::NoVideo => i18n::t("pip.no-video"),
        Outcome::Framed => i18n::t("pip.framed"),
        Outcome::Disabled => i18n::t("pip.disabled"),
        Outcome::NotReady => i18n::t("pip.not-ready"),
        Outcome::Failed => i18n::t("pip.failed"),
    };
    page_tools::say(app, text);
}

/// The calls, one from the other's completion: the main frame, a world in
/// it, the look, and the gesture if there is something to take.
fn run(devtools: DevTools, done: impl FnOnce(Outcome) + 'static) {
    let next = devtools.clone();
    devtools.call("Page.getFrameTree", "{}", move |reply| {
        let Some(frame) = reply.as_deref().and_then(main_frame) else { return done(Outcome::Failed) };
        let params = json!({ "frameId": frame, "worldName": "taser-pip" }).to_string();
        let devtools = next.clone();
        next.call("Page.createIsolatedWorld", &params, move |reply| {
            let Some(world) = reply.as_deref().and_then(world_id) else { return done(Outcome::Failed) };
            let again = devtools.clone();
            devtools.call("Runtime.evaluate", &evaluate(world, false), move |reply| match answer(reply.as_deref()) {
                Answer::Done(outcome) => done(outcome),
                Answer::Ready => again.call("Runtime.evaluate", &evaluate(world, true), move |reply| {
                    done(match answer(reply.as_deref()) {
                        Answer::Done(outcome) => outcome,
                        Answer::Ready => Outcome::Failed,
                    });
                }),
            });
        });
    });
}

/// The id of the page's main frame, from `Page.getFrameTree`.
fn main_frame(reply: &str) -> Option<String> {
    let value: Value = serde_json::from_str(reply).ok()?;
    let id = value.pointer("/frameTree/frame/id")?.as_str()?;
    (1..=64).contains(&id.len()).then(|| id.to_owned())
}

/// The script world's id, from `Page.createIsolatedWorld`.
fn world_id(reply: &str) -> Option<i64> {
    serde_json::from_str::<Value>(reply).ok()?.get("executionContextId")?.as_i64()
}

/// `Runtime.evaluate` of the script in `world`; `enter` is also whether it
/// runs with a user gesture.
fn evaluate(world: i64, enter: bool) -> String {
    json!({
        "expression": format!("({SCRIPT})({enter})"),
        "contextId": world,
        "userGesture": enter,
        "awaitPromise": true,
        "returnByValue": true,
    })
    .to_string()
}

/// What `Runtime.evaluate` brought back. Anything but the script's own words,
/// a thrown error included, is a failure.
fn answer(reply: Option<&str>) -> Answer {
    let value: Value = reply.and_then(|r| serde_json::from_str(r).ok()).unwrap_or_default();
    let said = match value.get("exceptionDetails") {
        None => value.pointer("/result/value").and_then(Value::as_str),
        Some(_) => None,
    };
    Answer::Done(match said {
        Some("ready") => return Answer::Ready,
        Some("entered") => Outcome::Entered,
        Some("left") => Outcome::Left,
        Some("none") => Outcome::NoVideo,
        Some("framed") => Outcome::Framed,
        Some("disabled") => Outcome::Disabled,
        Some("not-ready") => Outcome::NotReady,
        _ => Outcome::Failed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(word: &str) -> String {
        json!({ "result": { "type": "string", "value": word } }).to_string()
    }

    #[test]
    fn reads_only_the_scripts_own_words() {
        for (word, outcome) in [
            ("entered", Outcome::Entered),
            ("left", Outcome::Left),
            ("none", Outcome::NoVideo),
            ("framed", Outcome::Framed),
            ("disabled", Outcome::Disabled),
            ("not-ready", Outcome::NotReady),
        ] {
            assert_eq!(answer(Some(&said(word))), Answer::Done(outcome), "{word}");
        }
        assert_eq!(answer(Some(&said("ready"))), Answer::Ready);
        let thrown = json!({ "result": { "value": "entered" }, "exceptionDetails": {} }).to_string();
        for bad in [said("Entered"), said(""), thrown, r#"{"result":{"value":1}}"#.into(), "[".into(), "{}".into()] {
            assert_eq!(answer(Some(&bad)), Answer::Done(Outcome::Failed), "{bad}");
        }
        assert_eq!(answer(None), Answer::Done(Outcome::Failed));
    }

    #[test]
    fn takes_ids_of_the_expected_shape_only() {
        let tree = |id: &str| json!({ "frameTree": { "frame": { "id": id } } }).to_string();
        assert_eq!(main_frame(&tree("AB12")).as_deref(), Some("AB12"));
        assert_eq!(main_frame(&tree("")), None);
        assert_eq!(main_frame(&tree(&"a".repeat(65))), None);
        assert_eq!(main_frame(r#"{"frameTree":{"frame":{"id":7}}}"#), None);
        assert_eq!(main_frame("{}"), None);
        assert_eq!(world_id(r#"{"executionContextId":12}"#), Some(12));
        assert_eq!(world_id(r#"{"executionContextId":"12"}"#), None);
        assert_eq!(world_id(""), None);
    }

    #[test]
    fn only_the_taking_run_has_a_user_gesture() {
        for enter in [false, true] {
            let params: Value = serde_json::from_str(&evaluate(3, enter)).unwrap();
            assert_eq!(params["userGesture"], enter);
            assert_eq!(params["contextId"], 3);
            assert!(params["expression"].as_str().is_some_and(|e| e.ends_with(&format!("}})({enter})"))));
        }
    }
}
