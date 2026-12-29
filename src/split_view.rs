//! Split view on screen: where the two panes of a pair go and what the app
//! does with them. Which tabs make a pair is `tabs::split`'s business.
//!
//! The pair of the active tab is on screen. While it is, the UI webview covers
//! the whole window under the two page views (as with the tab column) and
//! draws what is around and between them: each pane's outline and the divider.

use crate::app::{App, MESSAGE_HEIGHT};
use crate::tabs::{Ratio, Split, TabId};
use wry::Rect;
use wry::dpi::{LogicalPosition, LogicalSize};

/// The narrowest a pane is drawn (logical px). A window with less room than
/// two of these shows the active half alone.
pub const PANE_MIN: f64 = 300.0;
/// The divider between the panes.
pub const GAP: f64 = 8.0;
/// Room around a page for its pane's outline.
pub const EDGE: f64 = 3.0;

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
    /// fullscreen (the active tab has it all) or has no room for two.
    pub fn split_shown(&self) -> Option<Split> {
        let win = self.win();
        if win.fullscreen.on() {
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

    /// The keyboard went into the page of tab `id`: in the pane beside the
    /// active one, that makes it the active tab. The keyboard is there
    /// already, so nothing moves it.
    pub fn on_view_focused(&mut self, id: TabId) {
        let beside = self.win().tabs.active() != Some(id) && self.win().panes.is_some_and(|p| p.holds(id));
        if beside && self.win_mut().tabs.activate(id) {
            self.split_changed();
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
