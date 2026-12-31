//! Split view on screen: where the two panes of a pair go and what the app
//! does with them. Which tabs make a pair is `tabs::split`'s business.
//!
//! The pair of the active tab is on screen. While it is, the UI webview covers
//! the whole window under the two page views (as with the tab column) and
//! draws what is around and between them: each pane's outline and the divider.

use crate::app::{App, MESSAGE_HEIGHT};
use crate::commands::Shortcut;
use crate::native;
use crate::tabs::{Ratio, Split, TabId};
use crate::win::Origin;
use std::time::{Duration, Instant};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{Rect, WebView};

/// The narrowest a pane is drawn (logical px). A window with less room than
/// two of these shows the active half alone.
pub const PANE_MIN: f64 = 300.0;
/// The divider between the panes.
pub const GAP: f64 = 8.0;
/// Room around a page for its pane's outline.
pub const EDGE: f64 = 3.0;

/// How soon after the keyboard was put back into the overlay a blur it
/// reports is taken as the echo of having lost it.
const GRAB_BLUR: Duration = Duration::from_millis(500);

/// Which of a window's webviews last had the keyboard by right: where
/// `give_keyboard_back` puts it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeyboardIn {
    /// The active tab's page or reader view.
    #[default]
    Page,
    Strip,
    Overlay,
}

/// Whether an app shortcut typed in the view of tab `from` is ignored. Only
/// the active tab's keys act: a page that has taken the keyboard must not
/// have the next ones act on the tab beside it. Honoured all the same: keys
/// still queued from the view a switch is leaving (`placing`), and the
/// other-pane shortcut, which goes to where the keyboard already is.
pub fn stray(from: TabId, active: Option<TabId>, placing: bool, sc: Shortcut) -> bool {
    active != Some(from) && !placing && sc != Shortcut::OtherPane
}

/// A rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    /// Where the page of a pane with this frame goes: inside the outline.
    pub fn page(self) -> Rect {
        Rect {
            position: LogicalPosition::new(self.x + EDGE, self.y + EDGE).into(),
            size: LogicalSize::new((self.width - 2.0 * EDGE).max(0.0), (self.height - 2.0 * EDGE).max(0.0)).into(),
        }
    }
}

/// Whether two panes fit in `width`.
pub fn fits(width: f64) -> bool {
    width >= 2.0 * PANE_MIN + GAP
}

/// The frames of the left and right pane in `area`, the divider's `GAP`
/// between them. Neither is narrower than `PANE_MIN` while there is room.
pub fn frames(area: Area, ratio: Ratio) -> (Area, Area) {
    let panes = (area.width - GAP).max(0.0);
    let mut left = (panes * f64::from(ratio.permille()) / 1000.0).floor();
    if panes >= 2.0 * PANE_MIN {
        left = left.clamp(PANE_MIN, panes - PANE_MIN);
    }
    let right = Area { x: area.x + left + GAP, width: panes - left, ..area };
    (Area { width: left, ..area }, right)
}

/// What the UI page draws around and between the panes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    pub left: Area,
    pub right: Area,
    pub left_active: bool,
    /// The divider's place in thousandths, and the range it has in this window.
    pub now: u16,
    pub min: u16,
    pub max: u16,
}

impl Drawn {
    pub fn new(area: Area, ratio: Ratio, left_active: bool) -> Self {
        let (left, right) = frames(area, ratio);
        let panes = (left.width + right.width).max(1.0);
        // Whole thousandths of the two panes: inside 0..=1000, so the casts
        // cannot lose anything.
        let permille = |width: f64| (width * 1000.0 / panes).clamp(0.0, 1000.0);
        let min = (permille(PANE_MIN).ceil() as u16).clamp(Ratio::MIN, Ratio::HALF.permille());
        let max = (permille(panes - PANE_MIN).floor() as u16).clamp(Ratio::HALF.permille(), Ratio::MAX);
        let now = (permille(left.width).round() as u16).clamp(min, max);
        Self { left, right, left_active, now, min, max }
    }

    /// The call that tells the UI page: `xb.split`. Numbers only.
    pub fn script(drawn: Option<&Self>) -> String {
        let Some(d) = drawn else { return "xb.split(null)".into() };
        format!(
            "xb.split({{x:{},y:{},height:{},left:{},gap:{GAP},right:{},active:{},now:{},min:{},max:{}}})",
            d.left.x,
            d.left.y,
            d.left.height,
            d.left.width,
            d.right.width,
            u8::from(!d.left_active),
            d.now,
            d.min,
            d.max
        )
    }
}

impl App {
    /// The pair on screen: the active tab's, unless the window is in
    /// fullscreen (the active tab has it all), has the "Customize" panel up
    /// (docked at the right, it would lie over one of the two, or over half
    /// of the new tab page it is for) or has no room for two.
    pub fn split_shown(&self) -> Option<Split> {
        let win = self.win();
        if win.fullscreen.on() || crate::customize::up(self) {
            return None;
        }
        let pair = win.tabs.split_of(win.tabs.active()?)?;
        // A minimized window has no size; what it showed stays as it is, and
        // a pair that was not on screen is not put there (its pages would be
        // woken or loaded unseen).
        if win.window.is_minimized() {
            return win.panes.is_some_and(|shown| shown.holds(pair.left) && shown.holds(pair.right)).then_some(pair);
        }
        fits(self.size().width - self.side()).then_some(pair)
    }

    /// The room the two panes share: below the rows and beside the tab column.
    /// Without a column a message line has its own room above them, as the UI
    /// webview is under the pages and cannot lie over them.
    fn pane_area(&self) -> Area {
        let size = self.size();
        let side = self.side();
        let mut y = self.top_rows().height();
        if side == 0.0 && self.win().fullscreen.notice_up() {
            y += MESSAGE_HEIGHT;
        }
        Area { x: side, y, width: (size.width - side).max(0.0), height: (size.height - y).max(0.0) }
    }

    /// Where tab `id`'s page goes: its pane while its pair is on screen, else
    /// the whole content area.
    pub fn content_bounds_of(&self, id: TabId) -> Rect {
        match self.split_shown() {
            Some(pair) if pair.holds(id) => {
                let (left, right) = frames(self.pane_area(), pair.ratio);
                if pair.left == id { left.page() } else { right.page() }
            }
            _ => self.content_bounds(),
        }
    }

    /// Whether tab `id` of the current window is one the user sees.
    pub fn on_screen(&self, id: TabId) -> bool {
        self.win().tabs.active() == Some(id) || self.split_shown().is_some_and(|p| p.holds(id))
    }

    /// Tells the current window's UI page what to draw for the panes, when
    /// that is not what it was told last.
    pub fn send_split(&mut self) {
        let drawn = self
            .split_shown()
            .map(|pair| Drawn::new(self.pane_area(), pair.ratio, self.win().tabs.active() == Some(pair.left)));
        if self.win().split_sent != Some(drawn) && self.win().ui.evaluate_script(&Drawn::script(drawn.as_ref())).is_ok()
        {
            self.win_mut().split_sent = Some(drawn);
        }
    }

    /// The pair or the active tab may have changed: puts the screen right.
    fn split_changed(&mut self) {
        self.sync_visibility();
        self.win_mut().dirty = true;
    }

    /// A press (a mouse button, a finger or a pen) in a view of tab `id`. In
    /// the pane beside the active one it makes that tab the active one; the
    /// keyboard merely going there does not (`on_view_focused`).
    pub fn on_view_pressed(&mut self, id: TabId) {
        if !self.on_screen(id) {
            return;
        }
        let win = self.win_mut();
        // Said here too: the press stands even if the view cannot be focused.
        win.keyboard.set(KeyboardIn::Page);
        win.grab_blur = None;
        win.tabs.forget_grabs(id);
        if win.tabs.active() == Some(id) || !win.tabs.activate(id) {
            return;
        }
        self.split_changed();
        // The press says where the keyboard is wanted: not where a switch by
        // another way would put it (a blank tab's address bar). It may have
        // been handed back from this view since it went down.
        self.win_mut().focus_pending = false;
        if let Some(v) = self.shown_view(id) {
            self.focus_view(v);
        }
    }

    /// The keyboard went into the page or reader view of tab `id`. For a tab
    /// that is not the active one, and without a press, it is undone: the tab
    /// would become the one in the address bar, under what the user is typing.
    /// (WebView2 has not been seen to let a page do this, by its opener's
    /// `focus()` or its own; that is not relied on.) A screen reader's focus
    /// alone does not switch either; the other-pane shortcut and the tab strip
    /// do.
    pub fn on_view_focused(&mut self, id: TabId) {
        #[cfg(feature = "selftest")]
        if self.win().tabs.active() != Some(id) {
            crate::selftest::trace(&format!(
                "focus event of tab {id}, not the active one: has the keyboard {}, switch pending {}",
                self.has_keyboard(id),
                self.win().focus_pending
            ));
        }
        if self.win().tabs.active() == Some(id) {
            // An event can be out of date, and the overlay up by now.
            if self.has_keyboard(id) {
                self.win().keyboard.set(KeyboardIn::Page);
            }
            return;
        }
        // A switch of this pass has yet to place the keyboard.
        let placing = self.win().focus_pending && !self.win().overlay.mode.owns_keyboard();
        // An event can be out of date: only a view that has the keyboard now
        // is acted on (and counted).
        if !placing && self.has_keyboard(id) {
            self.refuse_focus(id);
        }
    }

    /// Whether the keyboard is in the page or the reader view of tab `id`.
    fn has_keyboard(&self, id: TabId) -> bool {
        self.view(id).is_some_and(native::has_keyboard)
            || crate::reader::view(self, id).is_some_and(native::has_keyboard)
    }

    /// Tab `id`, not the active one, has taken the keyboard without a press:
    /// it goes back, and a pane that keeps taking it is separated.
    fn refuse_focus(&mut self, id: TabId) {
        self.take_back_keyboard(id);
        if self.win().panes.is_some_and(|p| p.holds(id)) && self.win_mut().tabs.note_grab(id) {
            log!("tab {id}: it kept taking the keyboard, its split view is separated");
            self.separate_split(id);
        }
    }

    /// Takes the keyboard out of tab `id`'s page. A hand-back can fail (there
    /// may be no view to take it), and it must not stay there: the strip is
    /// ours and takes it then.
    fn take_back_keyboard(&mut self, id: TabId) {
        self.give_keyboard_back();
        if self.has_keyboard(id) {
            log!("tab {id}: the keyboard could not be handed back, the strip takes it");
            // Nothing in it that reads text or Enter may get what is typed.
            let _ = self.win().ui.evaluate_script("xb.park()");
            self.focus_strip();
        }
    }

    /// Moves the keyboard to the current window's strip and records that it
    /// is there.
    pub fn focus_strip(&self) {
        if self.win().ui.focus().is_ok() {
            self.win().keyboard.set(KeyboardIn::Strip);
        }
    }

    /// As `focus_strip`, for a page or reader view.
    pub fn focus_view(&self, view: &WebView) {
        if view.focus().is_ok() {
            self.win().keyboard.set(KeyboardIn::Page);
        }
    }

    /// The pane beside the active one, if the keyboard is in it.
    fn pane_beside_with_keyboard(&self) -> Option<TabId> {
        let pair = self.win().panes?;
        let active = self.win().tabs.active();
        [pair.left, pair.right].into_iter().find(|&id| Some(id) != active && self.has_keyboard(id))
    }

    /// The current window has become the focused one: the keyboard must not
    /// have stayed beside (a hand-back that failed raises no second event).
    pub fn check_pane_keyboard(&mut self) {
        if let Some(id) = self.pane_beside_with_keyboard() {
            self.take_back_keyboard(id);
        }
    }

    /// Puts the keyboard back where it last was by right: the overlay while it
    /// still owns it (a question stays open and unanswered), the strip, else
    /// the active tab's view. An overlay that is up without having had the
    /// keyboard since (the close question after a press on a page) gets
    /// nothing of what is being typed.
    fn give_keyboard_back(&mut self) {
        let win = self.win();
        let overlay = (win.keyboard.get() == KeyboardIn::Overlay && win.overlay.mode.owns_keyboard())
            .then(|| win.overlay.view())
            .flatten();
        if let Some(v) = overlay {
            let _ = v.focus();
            self.win_mut().grab_blur = Some(Instant::now());
        } else if win.keyboard.get() == KeyboardIn::Strip && !win.fullscreen.on() {
            self.focus_strip();
            // Losing it reset the address bar: what was typed there comes back.
            let _ = win.ui.evaluate_script("xb.resume()");
        } else if let Some(v) = self.active_view() {
            self.focus_view(v);
        }
    }

    /// Whether the overlay's blur that has just arrived only echoes a page
    /// taking the keyboard without a press. The blur and the focus event come
    /// in either order: the pane beside still has the keyboard, or it has just
    /// been taken back from it.
    pub fn blur_from_a_grab(&mut self) -> bool {
        let echo = self.win_mut().grab_blur.take().is_some_and(|at| at.elapsed() < GRAB_BLUR);
        echo || self.pane_beside_with_keyboard().is_some()
    }

    /// The keyboard went into the current window's strip (the address bar).
    pub fn on_strip_focused(&mut self) {
        let win = self.win_mut();
        win.keyboard.set(KeyboardIn::Strip);
        win.grab_blur = None;
    }

    /// The keyboard went into the current window's overlay. (`grab_blur`
    /// stays: this can be the event of the hand-back that set it.)
    pub fn on_overlay_focused(&mut self) {
        self.win().keyboard.set(KeyboardIn::Overlay);
    }

    /// An app shortcut typed in a webview (see `stray`).
    pub fn on_view_shortcut(&mut self, origin: Origin, sc: Shortcut) {
        let from = match origin {
            Origin::Win(_) => None,
            Origin::Tab(id) | Origin::Reader(id) => Some(id),
        };
        let win = self.win();
        let (active, placing) = (win.tabs.active(), win.focus_pending);
        if !from.is_some_and(|from| stray(from, active, placing, sc)) {
            self.on_shortcut(sc);
        }
    }

    /// Shows tab `id` beside the active tab, which stays active. Nothing
    /// happens for a tab that cannot be half of a pair.
    pub fn split_with(&mut self, id: TabId) {
        let Some(active) = self.win().tabs.active() else { return };
        if self.win_mut().tabs.join(active, id) {
            self.split_changed();
        }
    }

    pub fn separate_split(&mut self, id: TabId) {
        if self.win_mut().tabs.separate(id) {
            self.split_changed();
        }
    }

    pub fn swap_split_sides(&mut self, id: TabId) {
        if self.win_mut().tabs.swap_sides(id) {
            self.split_changed();
        }
    }

    /// The divider of the active tab's pair was moved to `permille`.
    pub fn set_split_ratio(&mut self, permille: u16) {
        let Some(active) = self.win().tabs.active() else { return };
        if self.win_mut().tabs.set_ratio(active, Ratio::new(permille)) {
            // The same pair at another place: the views only move.
            self.win_mut().panes = self.split_shown();
            self.layout();
            self.win_mut().dirty = true;
        }
    }

    /// The shortcut: a new tab beside the active one, or the pair apart.
    pub fn toggle_split(&mut self) {
        let Some(active) = self.win().tabs.active() else { return };
        if self.win().tabs.split_of(active).is_some() {
            self.separate_split(active);
        } else if self.win().tabs.can_split(active)
            // Its address is typed next, for the new pane.
            && let Some(new) = self.new_blank_tab()
            && self.win_mut().tabs.join(active, new)
        {
            self.split_changed();
        }
    }

    /// The shortcut: the keyboard to the other half of the pair.
    pub fn focus_other_pane(&mut self) {
        let other = self.win().tabs.active().and_then(|id| self.win().tabs.partner(id));
        if let Some(id) = other {
            self.win_mut().tabs.forget_grabs(id);
            self.activate(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Area = Area { x: 0.0, y: 76.0, width: 1208.0, height: 700.0 };

    #[test]
    fn the_panes_and_the_divider_fill_the_area() {
        for (permille, left) in [(500, 600.0), (150, 300.0), (850, 900.0), (300, 360.0)] {
            let (l, r) = frames(AREA, Ratio::new(permille));
            assert_eq!(l, Area { width: left, ..AREA }, "{permille}");
            assert_eq!(r, Area { x: left + GAP, width: 1200.0 - left, ..AREA }, "{permille}");
        }
        // Beside the tab column.
        let (l, r) = frames(Area { x: 220.0, ..AREA }, Ratio::HALF);
        assert_eq!((l.x, r.x, r.x + r.width), (220.0, 828.0, 1428.0));
    }

    #[test]
    fn no_pane_is_narrower_than_the_least_while_there_is_room() {
        let area = Area { width: 708.0, ..AREA };
        assert_eq!(frames(area, Ratio::new(0)).0.width, PANE_MIN);
        let (l, r) = frames(area, Ratio::new(u16::MAX));
        assert_eq!((l.width, r.width), (400.0, PANE_MIN));
    }

    #[test]
    fn an_area_too_small_gives_no_negative_size() {
        for width in [0.0, 5.0, 100.0] {
            let area = Area { width, height: 0.0, ..AREA };
            let (l, r) = frames(area, Ratio::HALF);
            assert!(l.width >= 0.0 && r.width >= 0.0, "{width}: {l:?} {r:?}");
            let d = Drawn::new(area, Ratio::HALF, true);
            assert!(d.min <= d.now && d.now <= d.max, "{d:?}");
        }
        let page = Area { width: 1.0, height: 1.0, ..AREA }.page();
        assert_eq!(page.size.to_logical::<f64>(1.0), LogicalSize::new(0.0, 0.0));
    }

    #[test]
    fn only_the_active_tabs_keys_act() {
        let mut ids = crate::tabs::TabIds::default();
        let (a, b) = (ids.next(), ids.next());
        assert!(!stray(a, Some(a), false, Shortcut::CloseTab));
        assert!(stray(b, Some(a), false, Shortcut::CloseTab));
        assert!(stray(b, None, false, Shortcut::NewTab));
        // Still queued from the view a switch is leaving.
        assert!(!stray(b, Some(a), true, Shortcut::CloseTab));
        // It goes to where the keyboard already is.
        assert!(!stray(b, Some(a), false, Shortcut::OtherPane));
    }

    #[test]
    fn two_panes_need_room_for_both() {
        assert!(!fits(607.0));
        assert!(fits(608.0));
        assert!(!fits(f64::NAN));
    }

    #[test]
    fn the_divider_has_the_range_the_window_leaves_it() {
        let wide = Drawn::new(AREA, Ratio::new(150), true);
        assert_eq!((wide.min, wide.now, wide.max), (250, 250, 750));
        let widest = Drawn::new(Area { width: 4008.0, ..AREA }, Ratio::HALF, true);
        assert_eq!((widest.min, widest.now, widest.max), (Ratio::MIN, 500, Ratio::MAX));
        let narrow = Drawn::new(Area { width: 608.0, ..AREA }, Ratio::new(850), false);
        assert_eq!((narrow.min, narrow.now, narrow.max), (500, 500, 500));
    }

    #[test]
    fn the_ui_page_is_told_numbers_only() {
        assert_eq!(Drawn::script(None), "xb.split(null)");
        assert_eq!(
            Drawn::script(Some(&Drawn::new(AREA, Ratio::HALF, false))),
            "xb.split({x:0,y:76,height:700,left:600,gap:8,right:600,active:1,now:500,min:250,max:750})"
        );
    }
}
