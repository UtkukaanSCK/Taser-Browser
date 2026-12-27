//! The heights of the rows along the top of a window. `ui/index.html` draws
//! them from the same numbers (`--tabs-h` and `--toolbar-h` in `input.css`).
//! Whatever starts under them or hangs from them asks `App::top_rows`.

/// The rows, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TopRows {
    /// The tab bar: the tabs and the window buttons.
    pub tabs: f64,
    /// The navigation buttons and the address field.
    pub toolbar: f64,
}

impl TopRows {
    pub const NORMAL: TopRows = TopRows { tabs: 36.0, toolbar: 40.0 };

    /// The toolbar's lower edge: what hangs from one of its controls starts
    /// here, over whatever is under the toolbar.
    pub const fn toolbar_bottom(self) -> f64 {
        self.tabs + self.toolbar
    }

    /// All the rows: the page, the panels and the questions start under them.
    pub const fn height(self) -> f64 {
        self.toolbar_bottom()
    }
}
