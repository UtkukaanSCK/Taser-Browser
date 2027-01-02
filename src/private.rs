//! The private window (#29, `docs/v0.5-design.md`): a window whose tabs live in
//! an in-memory WebView2 profile and leave nothing of themselves in Taser's
//! files.
//!
//! What makes a window private is `Win::private`, set when it is made
//! (`App::add_window`) and never changed. Everything that differs hangs from
//! that one flag, in the place each thing is done:
//!
//! - **The profile.** A private tab's webview is made InPrivate in the profile
//!   [`PROFILE`] (`App::create_view`), in Taser's own WebView2 environment, and
//!   dropped before its first load if WebView2 gave it another profile
//!   (`native::is_private`). WebView2 keeps the data in memory and discards it
//!   when the profile's last webview closes, so the last private window
//!   closing ends the private session. The strip and the overlay stay in the
//!   UI's profile (`ui::UI_PROFILE`): they hold no page of the user's.
//! - **Taser's files.** No history record (`App::on_page`), no entry on the
//!   closed-tabs stack (Ctrl+Shift+T does nothing in a private window), and
//!   "Clear browsing data" is not offered there (it is the normal profile's);
//!   the window is left out of
//!   `session.json` and `window.json` (`session`). A bookmark added there is
//!   the user's own choice and is kept (`bookmarks.json`), and so is a page put on
//!   the reading list; that one of those is opened there is not.
//! - **Other windows.** `App::content_view`, which stands for the default
//!   profile in settings, extensions, clearing at exit and the Web Store, never
//!   returns a private view (`App::private_view` reaches the private profile
//!   where a setting must). A tab does not move between a private and a normal
//!   window (`App::move_tab`). An address another program hands over goes to a
//!   normal window.
//! - **Extensions.** None run in the private profile, so there is no
//!   extensions button, page or popup there, and no Web Store install from it.
//! - **Downloads.** The file is saved in the download folder, as in other
//!   browsers' private modes, but the list is the window kind's own: a private
//!   download shows only in private windows' list and strip button, and none of
//!   it in a normal window's (`downloads::Downloads::mark_private`).
//! - **Look.** A "Private" mark in the strip (an icon and a word), the caption
//!   "Taser (private)" and a new tab page that says what is kept.
//!
//! What still reaches the disk, and what was not verified, is in
//! `docs/privacy-and-security.md`.

use crate::app::App;

/// The WebView2 profile of private tabs. WebView2 lower-cases its folder name
/// (`EBWebView\WV2Profile_xbprivate`), where it keeps databases without rows.
#[cfg(windows)]
pub const PROFILE: &str = "XbPrivate";

/// Tells the current window's strip that it is a private window (a normal one
/// is told nothing: its mark stays hidden). Sent when the strip is ready.
pub fn sync_ui(app: &App) {
    if app.win().private {
        let _ = app.win().ui.evaluate_script("xb.private(true)");
    }
}
