//! The heights of the rows along the top of a window. `ui/index.html` draws
//! them from the same numbers (`--tabs-h`, `--toolbar-h` and `--bar-h` in
//! `input.css`). Whatever starts under them or hangs from them asks
//! `App::top_rows`.

use crate::settings::Density;

/// The rows, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopRows {
    /// The tab bar: the tabs and the window buttons.
    pub tabs: f64,
    /// The navigation buttons and the address field.
    pub toolbar: f64,
    /// The bookmarks bar; 0 while there is none.
    pub bar: f64,
}

impl TopRows {
    pub const NORMAL: TopRows = TopRows { tabs: 36.0, toolbar: 40.0, bar: 0.0 };
    /// Lower, with every click area still 24px or more (`input.css`).
    pub const COMPACT: TopRows = TopRows { tabs: 30.0, toolbar: 34.0, bar: 0.0 };

    /// The rows of a window in `density`, with the bookmarks bar if `bar`.
    pub const fn of(density: Density, bar: bool) -> TopRows {
        let (rows, bar_height) = match density {
            Density::Normal => (TopRows::NORMAL, 32.0),
            Density::Compact => (TopRows::COMPACT, 28.0),
        };
        if bar { TopRows { bar: bar_height, ..rows } } else { rows }
    }

    /// The toolbar's lower edge: what hangs from one of its controls starts
    /// here, over whatever is under the toolbar.
    pub const fn toolbar_bottom(self) -> f64 {
        self.tabs + self.toolbar
    }

    /// All the rows: the page, the panels and the questions start under them.
    pub const fn height(self) -> f64 {
        self.toolbar_bottom() + self.bar
    }
}
