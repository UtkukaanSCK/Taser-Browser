//! The browser: a UI webview and one content webview per tab in each window
//! (the windows and what is one window's own are in `win`). All state lives
//! here; webviews only send events in and get state pushed out.

use crate::commands::{Shortcut, TopEdge, UiCommand};
use crate::containers::ContainerId;
use crate::i18n;
use crate::keymap::Chord;
use crate::native::{self, Proxy};
use crate::page_tools;
use crate::settings::BookmarksBar;
use crate::strip::{self, ClosedTabs};
use crate::tabs::{Placement, Rest, Split, TabId, TabIds};
use crate::top_rows::TopRows;
use crate::ui;
use crate::url::{self, Resolved};
use crate::wallpaper::Backdrop;
use crate::win::{MAX_WINDOWS, Origin, Win, WinId, Windows};
use std::time::Instant;
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::window::{ResizeDirection, Theme, Window};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

/// The rows' height as Taser starts: what the self-test measures against.
/// Everything else asks `App::top_rows`.
#[cfg(feature = "selftest")]
pub const UI_HEIGHT: f64 = TopRows::NORMAL.height();
/// The tab column's widths (logical px): as it starts, the range a chosen
/// one is kept in, and folded to its icons.
pub const SIDE_WIDTH: u16 = 220;
pub const SIDE_MIN: u16 = 160;
pub const SIDE_MAX: u16 = 400;
const SIDE_COLLAPSED: f64 = 48.0;
/// The width a narrow window keeps for the page beside the column.
const SIDE_PAGE_WIDTH: f64 = 400.0;

/// The tab column's own controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideCmd {
    /// `side-width:<px>`: its edge was dragged, or moved with the arrows.
    /// Kept in `SIDE_MIN..=SIDE_MAX`.
    Width(u16),
    /// `side-collapse`: its button, which folds it to the icons and back.
    Collapse,
}

/// What the program is told. Every event is for one window, or for none (the
/// profile's own state), and `App::handle` picks the window first (`route`):
/// - A window's strip, overlay and popup say which window in the event.
///   The `WinId` is held by the Rust closure that made the webview, never
///   read from a page, and `UiCommand` stays a closed set of strings.
/// - A tab's events carry the tab's `TabId`, which Taser counted; the window
///   is the one the tab is in when the event is handled.
/// - An event for a window or tab that has closed meanwhile is dropped.
#[derive(Debug)]
pub enum UserEvent {
    /// From a window's UI webview (the strip, the overlay or the popup;
    /// already origin-checked and parsed).
    Ui(WinId, UiCommand),
    /// From a settings tab's page (already origin-checked and parsed): the
    /// tab's, held by the closure that made its webview, so it follows the tab
    /// to another window.
    SettingsPage(TabId, crate::settings::SettingsCmd),
    /// An answer to the settings tab's site list (`site_list`); the list is
    /// the profile's.
    SiteList(crate::site_list::Done),
    /// A deleted container's data was cleared, or could not be
    /// (`containers::cleared`).
    ContainerCleared(ContainerId, bool),
    /// "Delete all saved passwords" has finished (`true`: in every profile;
    /// `settings::on_passwords_deleted`).
    PasswordsDeleted(bool),
    /// From a native key event in one of our webviews: where it was pressed.
    Shortcut(Origin, Shortcut),
    /// Keys pressed where a new shortcut is being waited for (`shortcut_page`).
    KeyCaptured(Origin, Chord),
    /// From a content webview. Untrusted: only updates that tab's display state.
    Page(TabId, PageEvent),
    /// A page asked for a new window (user-initiated, http/https only);
    /// `background` for Ctrl+click and middle click. `window` is WebView2's held request: the new tab's webview is
    /// handed to the page as the window it asked for, so it has `window.opener`.
    /// Without it (the request could not be held) the tab has no link.
    OpenTab { opener: TabId, url: String, background: bool, window: Option<native::NewWindowTicket> },
    /// A WebView2 process died or hung: a tab's, or a window's UI (its
    /// strip or overlay).
    ProcessFailed { origin: Origin, failure: Failure },
    /// The notice's or message line's timer of a window ran out (see
    /// `page_tools`).
    NoticeTimeout(WinId, u32),
    /// What became of a press of the picture-in-picture shortcut (`pip`).
    Pip(WinId, crate::pip::Outcome),
    /// Where a screenshot is, or `None` if there is none (`screenshot`).
    Screenshot(WinId, Option<crate::screenshot::Saved>),
    /// The tab history a window's Back or Forward list asked for.
    NavHistory(WinId, crate::nav_list::Answer),
    /// A full-page screenshot's picture has come, or its time is up
    /// (`full_page`, which finds the tab's window itself).
    FullPage(crate::full_page::Event),
    /// Whether the download folder `dir` is there, looked up off this thread
    /// by look number `look` (`settings`).
    FolderLooked { look: u64, dir: String, there: bool },
    /// A thread of the new tab page's picture is done (`newtab_look`).
    NewTabPicture(crate::newtab_look::PictureEvent),
    /// From a content webview's policy hooks (see `policy`). Untrusted.
    Policy(TabId, crate::policy::Event),
    /// The keyboard went into the page or reader view of this tab. That alone
    /// never changes the active tab (`App::on_view_focused`).
    ViewFocused(TabId),
    /// A mouse button, a finger or a pen went down in a view of this tab.
    ViewPressed(TabId),
    /// The keyboard went into this window's strip.
    StripFocused(WinId),
    /// The keyboard went into this window's overlay.
    OverlayFocused(WinId),
    /// A tab's reader view: its extraction has answered, or its page said
    /// something (see `reader`; already origin-checked and parsed).
    Reader(TabId, crate::reader::Event),
    /// Taser was started again (see `instance`): open this checked web
    /// address in a new tab of the window focused last, or with None open a
    /// blank new window.
    OpenFromOtherInstance(Option<String>),
    /// The history file has been read in the background (see `history`).
    HistoryLoaded,
    /// What was read from the browser things are brought over from
    /// (`import`).
    Import(Box<crate::import::Event>),
    /// The bookmarks file has been read in the background (see `bookmarks`).
    BookmarksLoaded,
    /// The site icons file has been read in the background (see `siteicons`).
    IconsLoaded,
    /// WebView2's download flyout state changed (see `downloads`). The
    /// counts are the profile's, shown in every window.
    Download(crate::downloads::Event),
    /// A download waits for its path, or its Save dialog closed (see
    /// `downloads::ask`).
    SaveAs(crate::downloads::SaveEvent),
    /// A WebView2 extension call has answered (see `extensions`).
    Extension(crate::extensions::Event),
    /// An extension switch or removal has waited long enough for WebView2
    /// (`ext_ui::OP_TIMEOUT`). The operation is the profile's, not a
    /// window's: it ends even if the window that asked has closed.
    ExtTimeout(crate::extensions::Op),
    /// A Web Store download or unpack has finished (see `webstore`).
    Store(crate::webstore::Event),
    /// A Web Store install ended: the version installed, or why not
    /// (`webstore::install_from_store`).
    StoreInstalled { id: String, result: Result<String, crate::webstore::Failure> },
    /// The update timer's tick (`webstore::start_update_timer`): a check
    /// may be due.
    UpdateTimer,
    /// The check for a newer Taser has answered (see `update`).
    Update(crate::update::Event),
    /// An entry of Taser's was chosen in the menu of this tab's page
    /// (`page_menu`): what it does, and with which address.
    PageMenu(TabId, crate::page_menu::Action, String),
    #[cfg(feature = "selftest")]
    Test(u32),
}

/// The window an event is for (see `route`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// This window; the event is dropped if it is gone.
    Win(WinId),
    /// The window this tab is in; dropped if the tab is gone.
    Tab(TabId),
    /// The profile's, not a window's: it runs with the window focused last
    /// as the current one, and tells every window what it changes.
    Profile,
    /// The Web Store job's, which belongs to the window of the tab it was
    /// asked on, else (that tab or window gone) to the one focused last.
    Store,
    /// No window: the current one stays (the self-test chooses its own).
    #[cfg(feature = "selftest")]
    Keep,
}

/// Every variant says here which window it is for, so a new one must choose.
fn route(event: &UserEvent) -> Route {
    let origin = |o: &Origin| match o {
        Origin::Win(w) => Route::Win(*w),
        Origin::Tab(t) | Origin::Reader(t) => Route::Tab(*t),
    };
    match event {
        UserEvent::Ui(win, _)
        | UserEvent::NoticeTimeout(win, _)
        | UserEvent::Pip(win, _)
        | UserEvent::Screenshot(win, _)
        | UserEvent::NavHistory(win, _)
        | UserEvent::StripFocused(win)
        | UserEvent::OverlayFocused(win) => Route::Win(*win),
        UserEvent::Shortcut(o, _) | UserEvent::KeyCaptured(o, _) | UserEvent::ProcessFailed { origin: o, .. } => {
            origin(o)
        }
        UserEvent::Page(tab, _)
        | UserEvent::SettingsPage(tab, _)
        | UserEvent::Reader(tab, _)
        | UserEvent::ViewFocused(tab)
        | UserEvent::ViewPressed(tab)
        | UserEvent::Policy(tab, _)
        | UserEvent::PageMenu(tab, _, _)
        | UserEvent::OpenTab { opener: tab, .. } => Route::Tab(*tab),
        UserEvent::Extension(_) | UserEvent::Store(_) | UserEvent::StoreInstalled { .. } => Route::Store,
        UserEvent::OpenFromOtherInstance(_)
        | UserEvent::ExtTimeout(_)
        | UserEvent::HistoryLoaded
        | UserEvent::Import(_)
        | UserEvent::BookmarksLoaded
        | UserEvent::IconsLoaded
        | UserEvent::Download(_)
        | UserEvent::SaveAs(_)
        | UserEvent::UpdateTimer
        | UserEvent::Update(_)
        | UserEvent::SiteList(_)
        | UserEvent::ContainerCleared(_, _)
        | UserEvent::PasswordsDeleted(_)
        | UserEvent::FolderLooked { .. }
        | UserEvent::NewTabPicture(_)
        | UserEvent::FullPage(_) => Route::Profile,
        #[cfg(feature = "selftest")]
        UserEvent::Test(_) => Route::Keep,
    }
}

#[derive(Debug)]
pub enum PageEvent {
    Title(String),
    Url(String),
    /// Another document is in the tab (not a `pushState` or a `#fragment`).
    /// It may name itself much later, so until then the title is the old one.
    NewDocument,
    Loading(bool),
    History {
        back: bool,
        forward: bool,
    },
    /// The page called `window.close()` (and WebView2 allowed it).
    CloseRequested,
    /// The page's icon as a checked PNG `data:` URL (see `native::png_data_url`);
    /// None while a new document has none yet. `site` is the site (see
    /// `history::site_of`) of the page WebView2 gave the icon for: the key the
    /// icon is kept under for the new tab page (see `siteicons`). Empty with no icon,
    /// or if it may be another site's.
    Favicon {
        icon: Option<String>,
        site: String,
    },
    Audio {
        playing: bool,
        muted: bool,
    },
    /// The tab's zoom factor changed (keys, indicator, Ctrl+wheel).
    Zoom(f64),
    /// A page element entered (true) or left element fullscreen.
    Fullscreen(bool),
    /// A navigation started; `user`: WebView2 says the user started it
    /// (a link click), as opposed to a script or redirect.
    Navigating {
        nav: u64,
        user: bool,
    },
    /// Navigation `nav` was stopped for `url` to load in its place: https
    /// for http, or the address without tracking parameters (`privacy`).
    Rewrite {
        url: String,
        nav: u64,
    },
    /// Navigation `nav` completed successfully: a history entry (checked there).
    Visited {
        url: String,
        title: String,
        nav: u64,
    },
    /// The new tab page's script has run in the tab (`newtab::fill`). From
    /// that script's own completion callback, not from the page.
    BlankWritten,
    /// The page asked for a permission (`native::attach_permission_watch`).
    PermissionAsked,
    /// WebView2 did not suspend the tab (`sleep`).
    SleepRefused,
    /// The profile's permission settings (`None`: unreadable), read before
    /// the tab is put to sleep (`sleep::checked`).
    SleepCheck(Option<Vec<native::PermissionSetting>>),
    /// A long-asleep page's answer: how far down it is scrolled, or None if
    /// it must stay (`tab_release`).
    ReleaseCheck(Option<u32>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The shared WebView2 browser process exited; every webview is dead.
    Browser,
    RendererExited,
    RendererUnresponsive,
}

/// How often Ctrl is looked at while Ctrl+Tab walks the order of use.
const CTRL_POLL: std::time::Duration = std::time::Duration::from_millis(30);

/// The UI is reloaded after a renderer failure, but not after this many
/// failures within `UI_FAILURE_WINDOW`.
const UI_FAILURE_LIMIT: usize = 3;
const UI_FAILURE_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);

/// Records a UI renderer failure at `now` in `recent` (forgetting ones older
/// than `UI_FAILURE_WINDOW`). True when this one reaches `UI_FAILURE_LIMIT`.
fn ui_failed_too_often(recent: &mut Vec<std::time::Instant>, now: std::time::Instant) -> bool {
    recent.retain(|t| now.saturating_duration_since(*t) < UI_FAILURE_WINDOW);
    recent.push(now);
    recent.len() >= UI_FAILURE_LIMIT
}

/// What is shared by every window, and the windows (`wins`). A window's own
/// state is reached with `win()` / `win_mut()`, which mean the window the
/// event being handled belongs to (`select_window`).
///
/// Where a function needs a window's state and a shared field at the same
/// time, `win()` / `win_mut()` borrow all of `App`: take the window through
/// the field instead, `app.wins.current_mut()`, which leaves the other
/// fields free to borrow.
// Field order is drop order: the windows go first, and each `Win` drops its
// webviews before its tao window (see `win`). The WebView2 environment and
// context are only shared handles that every webview has by then let go.
pub struct App {
    pub wins: Windows<Win>,
    /// Tab ids, one counter for all windows (see `TabIds`).
    pub tab_ids: TabIds,
    #[cfg(windows)]
    pub(crate) environment: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
    pub(crate) context: WebContext,
    /// What content views are told the browser is (see `identity`).
    #[cfg(windows)]
    pub(crate) identity: native::BrowserIdentity,
    /// Ctrl+Shift+T stack (see `strip`).
    pub closed: ClosedTabs,
    proxy: Proxy,
    /// Self-test only: what `in_front` answers instead of asking Windows
    /// (None = ask Windows), so checks do not depend on who uses the desktop.
    #[cfg(feature = "selftest")]
    pub foreground: Option<bool>,
    /// Self-test only: the unused time after which a tab sleeps, in place of
    /// the setting's minutes (see `sleep`).
    #[cfg(feature = "selftest")]
    pub sleep_after_override: Option<std::time::Duration>,
    /// Self-test only: how long a tab sleeps before its page is closed, in
    /// place of `tab_release`'s hour.
    #[cfg(feature = "selftest")]
    pub release_after_override: Option<std::time::Duration>,
    /// The tab last kept awake because its site may notify.
    #[cfg(feature = "selftest")]
    pub kept_to_notify: Option<TabId>,
    /// The tab last kept awake for a picture-in-picture window.
    #[cfg(feature = "selftest")]
    pub kept_floating: Option<TabId>,
    /// Self-test only: what `walk_held` answers instead of asking Windows.
    #[cfg(feature = "selftest")]
    pub ctrl: Option<bool>,
    /// When the next tab is to sleep (`sleep::tick`).
    pub sleep_due: Option<Instant>,
    /// Self-test only: the window `bring_to_front` was last asked for, or the
    /// one made to come to the front (`NewWindow::to_front`).
    #[cfg(feature = "selftest")]
    pub brought_forward: Option<WinId>,
    /// Set when the app must quit with an error dialog (after the loop ends).
    pub fatal: Option<crate::exit_log::Fatal>,
    /// session.json / window.json (see `session`).
    pub persist: crate::session::Persist,
    /// history.jsonl (see `history`).
    pub history: crate::history::History,
    /// bookmarks.json (see `bookmarks`).
    pub bookmarks: crate::bookmarks::Bookmarks,
    /// site-icons.json: the icons of the new tab page's tiles (see `siteicons`).
    pub icons: crate::siteicons::SiteIcons,
    /// settings.json (see `settings`).
    pub settings: crate::settings::State,
    /// Downloads of this session (see `downloads`).
    pub downloads: crate::downloads::Downloads,
    pub containers: crate::containers::Containers,
    /// Set while tabs are closed in a window other than the one the user is
    /// in: a webview made for the tab that takes their place must not take the
    /// keyboard, which could bring that window to the front.
    pub views_unfocused: bool,
    /// Certificate errors, crashed tabs, external launches (see `policy`).
    pub policy: crate::policy::State,
    /// Full-page screenshots under way (`full_page`).
    pub full_pages: crate::full_page::Captures,
    /// extensions.json and the content profile's extensions (see `extensions`).
    pub extensions: crate::extensions::Extensions,
    /// The Web Store install or removal under way (see `webstore`).
    pub webstore: crate::webstore::State,
    /// What this start is bringing over from another browser.
    pub import: crate::import::Session,
    /// The Extensions page: the operations under way and its status line
    /// (see `ext_ui`).
    pub ext_ui: crate::ext_ui::ExtUi,
    /// update.json and the check for a newer Taser (see `update`).
    pub update: crate::update::State,
    /// What other starts handed over, to drop a late or double one.
    handovers: crate::instance::Repeats,
    /// Windows asked for and not made yet (see `NewWindow`).
    new_windows: Vec<NewWindow>,
    pub quit: bool,
}

/// A window to open. The event handler cannot make one (a tao window needs
/// the event loop's target), so it is asked for here and `main` makes it
/// right after the event.
#[derive(Debug, Default)]
pub struct NewWindow {
    /// A window of the last session: its tabs and its place. None for a new
    /// window with one new tab, beside the window focused last.
    pub saved: Option<crate::session::SavedWindow>,
    /// A closed window to bring back (`strip::reopen`), instead of `saved`.
    /// It goes back to the recently closed list if the window cannot be made.
    pub closed: Option<crate::strip::Taken>,
    /// A tab to move into the window, from the window that has it (the tab's
    /// context menu's "Move to new window"; `App::move_tab`). Then the window
    /// has that tab alone, and no new one.
    pub tab: Option<TabId>,
    /// A private window (#29): in-memory profile, nothing saved or recorded
    /// (see `private`). It never has `saved`, `closed` or `tab`: its tabs are
    /// not kept, and a tab does not move into one.
    pub private: bool,
    /// An address for the window's first tab, instead of the start page: an
    /// address another program handed over when no normal window was left
    /// to take it, or a link opened in a new window (`page_menu`).
    pub url: Option<String>,
    /// Bring the window in front of other programs' once it is made: it was
    /// asked for by a start of Taser, which is what the user is looking at.
    pub to_front: bool,
}

/// Palette background (the frame's color, `theme`), so nothing flashes white
/// in dark mode before first paint.
pub fn background(theme: Theme) -> (u8, u8, u8, u8) {
    palette(theme).frame.rgba()
}

/// The colors in use, in the window's light or dark.
fn palette(theme: Theme) -> crate::theme::Palette {
    crate::theme::current().palette(matches!(theme, Theme::Dark))
}

/// The new tab page's background (`--page` in `newtab`'s style). A blank
/// tab's webview starts with it, so the tab does not show WebView2's white
/// before that page is written in (`App::create_view`).
pub fn blank_background(theme: Theme) -> (u8, u8, u8, u8) {
    palette(theme).toolbar.rgba()
}

/// WebView2's own default background: what a page that sets none is drawn on.
const PAGE_BACKGROUND: (u8, u8, u8, u8) = (0xff, 0xff, 0xff, 0xff);

impl App {
    pub fn new(window: Window, proxy: Proxy, settings: crate::settings::State) -> wry::Result<Self> {
        let mut context = WebContext::new(crate::store::data_dir());
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let side = side_of(&settings.value, size.width);
        // The first strip makes the environment every other webview shares.
        let build = |context: &mut WebContext| {
            ui::build(
                &window,
                context,
                #[cfg(windows)]
                ui::Environment::New(settings.value.webrtc),
                &proxy,
                WinId::FIRST,
                // No tab yet: a bar for the new tab page only comes with the
                // first pass (`sync_rows`).
                ui_rect(
                    size,
                    side > 0.0,
                    TopRows::of(settings.value.density, settings.value.bookmarks_bar == BookmarksBar::Always),
                ),
                background(window.theme()),
            )
        };
        // Right after a previous instance exits, its WebView2 browser
        // processes may still hold the profile for a moment (ERROR_BUSY), or
        // still run with the arguments of before a change of the WebRTC
        // setting (ERROR_INVALID_STATE). Retry instead of failing to start.
        let mut ui = build(&mut context);
        let mut tries = 0;
        // (After a crash / hard kill the lock lasts ~30 s; then main() shows
        // an explanatory dialog rather than a blank window.)
        while ui.as_ref().is_err_and(|e| native::profile_busy(e).is_some_and(|busy| tries < busy.tries())) {
            tries += 1;
            native::destroy_children(&window);
            std::thread::sleep(std::time::Duration::from_millis(100));
            ui = build(&mut context);
        }
        if tries > 0 {
            crate::timing::mark(&format!("profile-busy-retries-{tries}"));
        }
        let ui = ui?;
        // The UI profile may keep an older appearance (the builder sets only
        // a chosen one); the overlay shares the profile.
        crate::settings::give_appearance(&ui);
        #[cfg(windows)]
        {
            native::attach_accelerators(&ui, Origin::Win(WinId::FIRST), &proxy)?;
            native::attach_focus(&ui, || UserEvent::StripFocused(WinId::FIRST), &proxy)?;
            native::attach_process_failed(&ui, Origin::Win(WinId::FIRST), &proxy)?;
        }
        #[cfg(windows)]
        let environment = wry::WebViewExtWindows::environment(&ui);
        // Asked now, so the answer is there when the first page loads.
        #[cfg(windows)]
        let identity = native::BrowserIdentity::ask(&window, &mut context, &environment);
        Ok(Self {
            #[cfg(windows)]
            environment,
            #[cfg(windows)]
            identity,
            wins: Windows::new(Win::new(window, ui)),
            tab_ids: TabIds::default(),
            #[cfg(feature = "selftest")]
            foreground: None,
            #[cfg(feature = "selftest")]
            brought_forward: None,
            fatal: None,
            closed: ClosedTabs::default(),
            proxy,
            context,
            handovers: crate::instance::Repeats::at_start(std::time::Instant::now()),
            new_windows: Vec::new(),
            #[cfg(feature = "selftest")]
            sleep_after_override: None,
            #[cfg(feature = "selftest")]
            release_after_override: None,
            #[cfg(feature = "selftest")]
            kept_to_notify: None,
            #[cfg(feature = "selftest")]
            kept_floating: None,
            #[cfg(feature = "selftest")]
            ctrl: None,
            sleep_due: None,
            persist: Default::default(),
            history: Default::default(),
            bookmarks: Default::default(),
            icons: Default::default(),
            settings,
            downloads: Default::default(),
            containers: Default::default(),
            views_unfocused: false,
            policy: Default::default(),
            full_pages: Default::default(),
            extensions: Default::default(),
            webstore: Default::default(),
            import: Default::default(),
            ext_ui: Default::default(),
            update: Default::default(),
            quit: false,
        })
    }

    /// The window the event being handled belongs to: `handle` picks it
    /// first (`route`), and it stays the one until another event picks.
    pub fn win(&self) -> &Win {
        self.wins.current()
    }

    pub fn win_mut(&mut self) -> &mut Win {
        self.wins.current_mut()
    }

    /// The id of `win()`, for a closure that will send an event back for
    /// this window (a webview's handler, a worker's answer).
    pub fn win_id(&self) -> WinId {
        self.wins.current_id()
    }

    /// Makes the window tao says an event is for the one `win()` means. False,
    /// and nothing changes, if it is not one of ours (it closed meanwhile): the
    /// event is dropped, as an unknown tab id is.
    pub fn select_window(&mut self, id: tao::window::WindowId) -> bool {
        let Some(found) = self.wins.find(|w| w.window.id() == id) else { return false };
        self.wins.select(found)
    }

    /// The window tab `id` is in, if the tab is still there.
    pub fn window_of_tab(&self, id: TabId) -> Option<WinId> {
        self.wins.find(|w| w.tabs.get(id).is_some())
    }

    /// Runs `f` once with each window as `win()`, then makes the window that
    /// was current current again. For what the profile changes and every
    /// window shows (the update dot, the downloads button, the theme). `f`
    /// must not close a window.
    pub fn each_window(&mut self, mut f: impl FnMut(&mut App)) {
        let keep = self.wins.current_id();
        for id in self.wins.ids() {
            if self.wins.select(id) {
                f(self);
            }
        }
        self.wins.select(keep);
    }

    /// Makes the window `event` is for the current one. False: the window or
    /// tab is gone, and the event is dropped.
    fn select_for(&mut self, event: &UserEvent) -> bool {
        match route(event) {
            Route::Win(id) => self.wins.select(id),
            Route::Tab(tab) => self.window_of_tab(tab).is_some_and(|id| self.wins.select(id)),
            Route::Profile => self.wins.select(self.wins.focused()),
            Route::Store => {
                let home = self.webstore.job_tab().and_then(|t| self.window_of_tab(t));
                self.wins.select(home.unwrap_or_else(|| self.wins.focused()))
            }
            #[cfg(feature = "selftest")]
            Route::Keep => true,
        }
    }

    /// Whether one more window may be asked for: fewer than `MAX_WINDOWS`,
    /// counting those asked for already.
    pub fn can_open_window(&self) -> bool {
        self.wins.len() + self.new_windows.len() < MAX_WINDOWS
    }

    /// Asks for a new window, to be made after this event (see `NewWindow`).
    /// False when there are as many as `MAX_WINDOWS`, counting those asked
    /// for.
    pub fn request_window(&mut self, new: NewWindow) -> bool {
        if !self.can_open_window() {
            return false;
        }
        self.new_windows.push(new);
        true
    }

    /// The next window asked for, to make.
    pub fn take_new_window(&mut self) -> Option<NewWindow> {
        (!self.new_windows.is_empty()).then(|| self.new_windows.remove(0))
    }

    /// Adds the window `window` (made by `main`) with its strip, and makes it
    /// the current one. It has no tab yet. Its strip shares the first one's
    /// WebView2 environment.
    pub fn add_window(
        &mut self,
        window: Window,
        placement: crate::session::WindowState,
        private: bool,
    ) -> wry::Result<WinId> {
        let id = self.wins.next_id();
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let side = side_of(&self.settings.value, size.width);
        let rows = self.top_rows();
        let ui = ui::build(
            &window,
            &mut self.context,
            #[cfg(windows)]
            ui::Environment::Shared(&self.environment),
            &self.proxy,
            id,
            ui_rect(size, side > 0.0, rows),
            background(window.theme()),
        )?;
        crate::settings::give_appearance(&ui);
        #[cfg(windows)]
        {
            native::attach_accelerators(&ui, Origin::Win(id), &self.proxy)?;
            native::attach_focus(&ui, move || UserEvent::StripFocused(id), &self.proxy)?;
            native::attach_process_failed(&ui, Origin::Win(id), &self.proxy)?;
        }
        let mut win = Win::new(window, ui);
        win.placement = placement;
        win.private = private;
        if !self.wins.add(id, win) {
            return Err(wry::Error::Io(std::io::Error::other("too many windows")));
        }
        self.wins.select(id);
        Ok(id)
    }

    /// Closes window `id` and only it; the last window closing quits. A
    /// normal one goes onto the recently closed list as one entry
    /// (Ctrl+Shift+T brings the window back), and it is not part of the next
    /// session save. The window being worked on stays so, unless it is the one
    /// closed: then it is the window focused last.
    pub fn close_window(&mut self, id: WinId) {
        if self.wins.len() <= 1 {
            // The last window ends the program; its tabs stay saved.
            if self.wins.get(id).is_some() {
                self.quit = true;
            }
            return;
        }
        let was = self.wins.current_id();
        if !self.wins.select(id) {
            return;
        }
        // What hangs from the window ends first (a question in the overlay
        // is answered "no", a popup closes), while the window can still say.
        crate::overlay::close(self);
        crate::popup::close(self, false);
        let tabs: Vec<TabId> = self.win().tabs.ids().collect();
        let private = self.win().private;
        // A private window is not remembered: Ctrl+Shift+T would bring it
        // back as a normal one.
        if !private {
            let placement = self.win().placement;
            self.closed.remember_window(&self.wins.current().tabs, placement);
        }
        for &tab in &tabs {
            crate::full_page::forget_view(self, tab, None);
            crate::privacy::forget(tab);
            native::forget_gpc(tab);
            page_tools::forget_tab(tab);
            crate::page_menu::forget_tab(tab);
            crate::downloads::forget_tab(self, tab);
        }
        crate::downloads::forget_parked_of(self, id);
        page_tools::forget_window(id);
        crate::bookmarks::on_window_closed(self, id);
        self.settings.sites.window_closed(id);
        // The webviews go before their window (`Win`'s field order).
        drop(self.wins.remove(id));
        // The last private window ended the private session: its downloads
        // leave the list too, as its cookies leave the profile (#29).
        if private && !self.wins.iter().any(|(_, w)| w.private) {
            self.downloads.forget_private();
        }
        crate::downloads::on_tabs_closed(self);
        // Closing another window leaves the one being worked on as it was.
        if was != id {
            self.wins.select(was);
        }
        self.persist.changed();
    }

    /// Moves tab `tab` from the window that has it into window `to`, and
    /// makes it the tab shown there, with its page as it was: the webview
    /// goes to the new window without a reload (`native::reparent`), and the
    /// tab keeps its id, so its events, downloads, prompts and fullscreen
    /// follow it (they are found by that id, `window_of_tab`). Pinned stays
    /// pinned. False, and nothing changes, for a tab that is not anywhere, a
    /// window that is not there, or a tab that is its window's only one (a
    /// window made for it would only take the old one's place; see
    /// `send_tab`). The order is the design note's ("Moving tabs between
    /// windows"). If Windows refuses to reparent the webview, the tab is
    /// reopened at its address in `to` instead (`reopen_in`), which loses its
    /// page state.
    pub fn move_tab(&mut self, tab: TabId, to: WinId) -> bool {
        let only = self.window_of_tab(tab).and_then(|from| self.wins.get(from)).is_none_or(|w| w.tabs.total() <= 1);
        !only && self.transfer_tab(tab, to)
    }

    /// The tab menu's "Move to window": as `move_tab`, into a window that was
    /// there already, so a window's only tab may go too, and the window it
    /// leaves empty is closed.
    pub fn send_tab(&mut self, tab: TabId, to: WinId) -> bool {
        let Some(from) = self.window_of_tab(tab) else { return false };
        if !self.transfer_tab(tab, to) {
            return false;
        }
        if self.wins.get(from).is_some_and(|w| w.tabs.is_empty()) {
            self.close_window(from);
        }
        true
    }

    /// The move itself. A window that had no other tab is left empty.
    fn transfer_tab(&mut self, tab: TabId, to: WinId) -> bool {
        let Some(from) = self.window_of_tab(tab) else { return false };
        if from == to {
            return false;
        }
        let (Some(source), Some(target)) = (self.wins.get(from), self.wins.get(to)) else { return false };
        // Never between a private and a normal window: the page's profile,
        // cookies and downloads would cross over (#29). Nor a second settings
        // tab into a window.
        if source.private != target.private || !source.tabs.get(tab).is_some_and(|t| target.tabs.takes(t)) {
            return false;
        }
        // 1. What hangs from the tab in its window ends first.
        self.wins.select(from);
        if self.win().fullscreen.page == Some(tab) {
            page_tools::on_switch(self, None);
        }
        crate::overlay::close(self);
        crate::popup::close(self, false);
        crate::reader::close(self, tab);
        // The webview moves first: if it cannot, nothing has changed yet.
        if let (Some(view), Some(target)) = (self.view(tab), self.wins.get(to))
            && let Err(e) = native::reparent(view, &target.window)
        {
            log!("tab {tab} cannot move its page to another window ({e}); reopening it there");
            return self.reopen_in(tab, to);
        }
        // 2. Out of the first window, whole, and its shown tab fixed.
        let Some(entry) = self.win_mut().tabs.take(tab) else { return false };
        let view = self.win().views.iter().position(|(v, _)| *v == tab).map(|i| self.win_mut().views.remove(i).1);
        if self.win().shown == Some(tab) {
            self.win_mut().shown = None;
        }
        self.win_mut().to_hide.retain(|id| *id != tab);
        self.fill();
        self.sync_visibility();
        self.win_mut().focus_pending = true;
        self.win_mut().dirty = true;
        // 3. Into the other, under the same id, and shown there.
        self.wins.select(to);
        if !self.win_mut().tabs.adopt(entry) {
            return false;
        }
        if let Some(view) = view {
            self.win_mut().views.push((tab, view));
        }
        page_tools::tab_in_window(tab, to);
        self.sync_visibility();
        self.win_mut().focus_pending = true;
        self.win_mut().dirty = true;
        self.persist.changed();
        true
    }

    /// `move_tab` when the webview cannot be reparented: a new tab at the
    /// same address, pinned state, zoom and mute in `to`, and then the old one
    /// closed (not remembered: it did not go away). The new tab comes first,
    /// so a tab that cannot be made leaves the old one where it was. The page
    /// starts again, so what was in it (scroll position, typed text, Back and
    /// Forward, playing media) is lost, and the tab has a new id. Its first
    /// load is not a new visit to the history: the user visited it before. A
    /// tab whose address is too long to keep whole stays where it is.
    fn reopen_in(&mut self, tab: TabId, to: WinId) -> bool {
        let from = self.wins.current_id();
        let Some(t) = self.win().tabs.get(tab) else { return false };
        if !t.address_is_whole() {
            log!("tab {tab} stays in its window: its address is too long to load again");
            return false;
        }
        let (url, pinned, zoom, muted, container) = (t.address().to_owned(), t.pinned(), t.zoom, t.muted, t.container);
        self.wins.select(to);
        let id = match self.open_tab_contained(&url, Placement::End, true, container) {
            Ok(id) => id,
            Err(e) => {
                log!("tab {tab} stays in its window: no new tab in the other ({e})");
                self.wins.select(from);
                return false;
            }
        };
        if let Some(t) = self.win_mut().tabs.get_mut(id) {
            t.user_nav_next = false;
        }
        if pinned {
            self.win_mut().tabs.set_pinned(id, true);
        }
        self.zoom_and_mute(id, zoom, muted);
        // Only now does the old tab go.
        self.wins.select(from);
        self.close_tab(tab, false);
        self.wins.select(to);
        self.persist.changed();
        true
    }

    /// Gives tab `id`, just made for the page another tab shows, that tab's
    /// zoom and mute.
    pub(crate) fn zoom_and_mute(&mut self, id: TabId, zoom: u16, muted: bool) {
        if self.win().tabs.get(id).is_some_and(|t| t.zoom != zoom) {
            page_tools::set_zoom(self, id, page_tools::zoom_factor_of(zoom));
        }
        if muted
            && self.view(id).is_some_and(|v| native::set_muted(v, true))
            && let Some(t) = self.win_mut().tabs.get_mut(id)
        {
            t.muted = true;
        }
    }

    pub(crate) fn size(&self) -> LogicalSize<f64> {
        self.win().window.inner_size().to_logical(self.win().window.scale_factor())
    }

    pub fn view(&self, id: TabId) -> Option<&WebView> {
        self.win().views.iter().find(|(i, _)| *i == id).map(|(_, v)| v)
    }

    /// What tab `id` puts in the content area: its reader view while that is
    /// open (see `reader`), else its page.
    pub(crate) fn shown_view(&self, id: TabId) -> Option<&WebView> {
        crate::reader::view(self, id).or_else(|| self.view(id))
    }

    /// `shown_view` of the active tab: what takes the keyboard and the size.
    pub(crate) fn active_view(&self) -> Option<&WebView> {
        self.shown_view(self.win().tabs.active()?)
    }

    /// Puts `shown_view` of tab `id` on top of the content area. A reader view
    /// takes the tab's zoom here, as it may have changed since it was shown.
    pub(crate) fn present(&self, id: TabId) {
        let Some(v) = self.shown_view(id) else { return };
        let _ = v.set_bounds(self.content_bounds_of(id));
        if crate::reader::view(self, id).is_some()
            && let Some(t) = self.win().tabs.get(id)
        {
            native::set_zoom_factor(v, f64::from(t.zoom) / 100.0);
        }
        native::raise(v);
        let _ = v.set_visible(true);
    }

    /// The webview of tab `id` if it shows a web page: not the page of a tab
    /// of Taser's own (settings), whose webview is in the UI profile and which
    /// has no site, zoom, mute or page to print.
    pub fn page_view(&self, id: TabId) -> Option<&WebView> {
        self.win().tabs.get(id).filter(|t| t.is_web()).and_then(|_| self.view(id))
    }

    /// `page_view` of the active tab.
    pub(crate) fn active_page_view(&self) -> Option<&WebView> {
        self.page_view(self.win().tabs.active()?)
    }

    /// What is on screen of the active web tab: its reader view while that is
    /// open, else its page. Find, Print and Screenshot act on it.
    pub(crate) fn shown_page(&self) -> Option<&WebView> {
        self.active_page_view().and_then(|_| self.active_view())
    }

    /// A webview of the content profile (the tabs' one; the UI has its own,
    /// `ui::UI_PROFILE`, and so has a tab of Taser's own), for profile-wide
    /// calls: the current window's active tab, else any tab of it, else any
    /// tab of any window. Never a private window's or a container's: those
    /// are in profiles of their own, and a profile-wide call (clearing data,
    /// extensions, a store install, the download folder) must not land there
    /// (#29; `private_view`, `container_views`).
    pub fn content_view(&self) -> Option<&WebView> {
        let own = (!self.win().private).then(|| self.win().uncontained_view()).flatten();
        own.or_else(|| self.wins.iter().filter(|(_, w)| !w.private).find_map(|(_, w)| w.uncontained_view()))
    }

    /// The page views of tabs in containers, in every window.
    pub fn container_views(&self) -> impl Iterator<Item = (ContainerId, &WebView)> {
        self.wins.iter().flat_map(|(_, w)| w.page_views().filter_map(|(t, v)| Some((w.tabs.get(*t)?.container?, v))))
    }

    /// The container of tab `id`, in whatever window it is.
    pub fn container_of(&self, id: TabId) -> Option<ContainerId> {
        self.wins.iter().find_map(|(_, w)| w.tabs.get(id))?.container
    }

    /// The container of the current window's active tab. Extensions are not
    /// in a container's profile, so what acts on them is off there.
    pub fn active_container(&self) -> Option<ContainerId> {
        self.container_of(self.win().tabs.active()?)
    }

    /// A webview of the private profile, from any private window: for the
    /// settings that must reach it as well (`settings`). None when there is
    /// no private window (the profile is gone with its last webview).
    pub fn private_view(&self) -> Option<&WebView> {
        self.wins.iter().filter(|(_, w)| w.private).find_map(|(_, w)| w.page_views().next().map(|(_, v)| v))
    }

    /// The active page's webview, in whatever profile it is; without one, a
    /// tab of the window outside containers (the window's own profile,
    /// private or not). For what is about the window's own pages (the site
    /// panel's permissions and cookies). None for a container tab without a
    /// webview: another profile's answers would not be its own.
    pub fn window_view(&self) -> Option<&WebView> {
        if let Some(view) = self.active_page_view() {
            return Some(view);
        }
        if self.active_container().is_some() {
            return None;
        }
        self.win().uncontained_view()
    }

    pub fn proxy(&self) -> &Proxy {
        &self.proxy
    }

    /// The width of the current window's tab column; 0 without one.
    pub fn side(&self) -> f64 {
        side_of(&self.settings.value, self.size().width)
    }

    /// The current window's rows along the top: the one place their heights
    /// come from.
    pub fn top_rows(&self) -> TopRows {
        TopRows::of(self.settings.value.density, self.bar_shown())
    }

    /// Whether the current window has the bookmarks bar.
    pub fn bar_shown(&self) -> bool {
        match self.settings.value.bookmarks_bar {
            BookmarksBar::Never => false,
            BookmarksBar::Always => true,
            // With two panes, either one: a click from pane to pane must not
            // move the pages under the pointer.
            BookmarksBar::NewTab => {
                let tabs = &self.win().tabs;
                let new_tab = |id| tabs.get(id).is_some_and(crate::newtab::shows_new_tab);
                match self.split_shown() {
                    Some(pair) => new_tab(pair.left) || new_tab(pair.right),
                    None => tabs.active().is_some_and(new_tab),
                }
            }
        }
    }

    /// Where the page goes: below the strip and beside the tab column, or the
    /// whole window in fullscreen.
    pub fn content_bounds(&self) -> Rect {
        if self.win().fullscreen.on() {
            return full_rect(self.size());
        }
        content_rect(self.size(), self.side(), self.top_rows())
    }

    /// Puts a new tab, with an id from the one counter, in the current window's
    /// list. No webview, not active.
    pub fn add_tab(&mut self, url: &str, placement: Placement) -> TabId {
        let id = self.tab_ids.next();
        page_tools::tab_in_window(id, self.wins.current_id());
        let id = self.win_mut().tabs.insert(id, url, placement);
        self.zoom_by_default(id);
        // A page of Taser's own is named by Taser, in the language in use.
        self.win_mut().tabs.retitle_settings(i18n::t("settings.title"));
        id
    }

    /// A web tab with no zoom of its own yet has the default one.
    fn zoom_by_default(&mut self, id: TabId) {
        let zoom = self.settings.value.default_zoom.percent();
        if let Some(t) = self.win_mut().tabs.get_mut(id).filter(|t| t.is_web()) {
            t.zoom = zoom;
        }
    }

    /// Creates a tab + webview. Returns the new id.
    ///
    /// Every tab opened here was asked for (a link the user clicked, an
    /// address from another program or the command line, a bookmark, a
    /// reopened tab), so its first load counts as the user's visit (see
    /// `history`); the last session's tabs come back through `session` and
    /// do not.
    pub fn open_tab(&mut self, url: &str, placement: Placement, activate: bool) -> wry::Result<TabId> {
        self.open_tab_in(url, placement, activate, None, None)
    }

    /// `open_tab` in a container; None is outside them, as `open_tab` is.
    pub fn open_tab_contained(
        &mut self,
        url: &str,
        placement: Placement,
        activate: bool,
        container: Option<ContainerId>,
    ) -> wry::Result<TabId> {
        self.open_tab_in(url, placement, activate, container, None)
    }

    /// `open_tab`, for a window a page asked for when it has `window`: the
    /// tab's webview is that window (see `create_view`).
    fn open_tab_in(
        &mut self,
        url: &str,
        placement: Placement,
        activate: bool,
        container: Option<ContainerId>,
        window: Option<native::NewWindowTicket>,
    ) -> wry::Result<TabId> {
        let id = self.add_tab(url, placement);
        // A private window has no containers, and neither has a page of
        // Taser's own.
        let private = self.win().private;
        if let Some(t) = self.win_mut().tabs.get_mut(id) {
            t.container = container.filter(|_| !private && t.is_web());
            t.user_nav_next = true;
            // Not a tab a page opened.
            t.new_tab_page = url == url::BLANK && !matches!(placement, Placement::OpenedBy(_));
        }
        if let Err(e) = self.create_view(id, activate, window) {
            self.win_mut().tabs.close(id);
            return Err(e);
        }
        if activate {
            self.win_mut().tabs.activate(id);
        }
        self.sync_visibility();
        self.win_mut().dirty = true;
        Ok(id)
    }

    /// Builds tab `id`'s webview and starts loading the tab's URL at its
    /// zoom. Tabs restored from the last session get theirs here on first
    /// activation (`sync_visibility`).
    ///
    /// `focused`: the new webview takes the keyboard when it is made (wry's
    /// default). A tab opened in the background must not: it would take it from
    /// the page the user is on, or from an overlay page that closes on losing it.
    ///
    /// `window`: the page that opened this tab is waiting for a window (see
    /// `NewWindowTicket`). The webview is made as any tab's (the same
    /// environment, and the private profile in a private window, which
    /// WebView2 requires of a window it hands over) and given to the page
    /// instead of being loaded: WebView2 loads the address the page asked
    /// for, through this tab's own hooks. An address that `privacy::before_load`
    /// would change is loaded as a plain tab instead (see the body).
    fn create_view(&mut self, id: TabId, focused: bool, window: Option<native::NewWindowTicket>) -> wry::Result<()> {
        // A page of Taser's own is made by its own builder: a window the page
        // asked for is always a web tab.
        if self.win().tabs.get(id).is_some_and(|t| !t.is_web()) {
            return self.create_settings_view(id, focused);
        }
        let Some((url, zoom, blank)) =
            self.win().tabs.get(id).map(|t| (t.url.clone(), t.zoom, t.new_tab_page && t.url == url::BLANK))
        else {
            return Ok(());
        };
        // (`load_url` comes last, but its address is settled now.)
        let cleaned = crate::privacy::before_load(id, &url);
        // A window privacy would change the address of (an https upgrade, a
        // tracking parameter) is not handed over: the request it was made for
        // would reach the site as the page asked, before the tab's hook could
        // stop it. The page gets `null` (the ticket drops) and the cleaned
        // address loads in this tab, without a link to the page.
        // (Dropped at once, so the page is not kept waiting while the webview is made.)
        let window = window.filter(|_| cleaned == url);
        let url = cleaned;
        let url = url.as_str();
        let handed = window.is_some();
        let p = self.proxy.clone();
        let bounds = self.content_bounds_of(id);
        // A private window's tabs are in the in-memory `XbPrivate` profile.
        let private = self.win().private;
        // A container's tabs are in its profile; one that is gone has no
        // profile to load them in.
        let container = self.win().tabs.get(id).and_then(|t| t.container);
        if let Some(c) = container {
            if self.containers.get(c).is_none() {
                return Err(wry::Error::Io(std::io::Error::other("the tab's container is gone")));
            }
            self.containers.mark_used(c);
        }
        // A new tab page is shown before its page is written in: until then
        // the webview would show WebView2's white (dark mode: a white flash),
        // so it starts on the page's own colour. White comes back once the
        // page is in (`PageEvent::BlankWritten`): a site that sets no background
        // of its own is drawn on white, as in any browser.
        let tint = blank.then(|| {
            let own = self.settings.value.newtab.blank_colour();
            own.unwrap_or_else(|| blank_background(self.win().window.theme()))
        });
        // No `with_url`: the content settings below must be in place before
        // the first navigation starts, so `load_url` comes last.
        let builder = WebViewBuilder::new_with_web_context(&mut self.context);
        let builder = match tint {
            Some(color) => builder.with_background_color(color),
            None => builder,
        };
        let builder = builder
            .with_bounds(bounds)
            .with_visible(false)
            .with_focused(focused)
            .with_incognito(private)
            .with_initialization_script_for_main_only(page_tools::NO_KEYBOARD_LOCK, false)
            // The Web Store's install and remove buttons (`cws`): in every
            // frame, so a subframe cannot reach the native dialog either.
            .with_initialization_script_for_main_only(crate::cws::HOOK_SCRIPT, false)
            .with_document_title_changed_handler(move |title| {
                let _ = p.send_event(UserEvent::Page(id, PageEvent::Title(title)));
            });
        #[cfg(windows)]
        let builder = {
            use wry::WebViewBuilderExtWindows;
            // Reusing the UI's environment skips creating a new one per tab.
            let builder = builder.with_environment(self.environment.clone());
            match container {
                Some(c) => builder.with_profile_name(c.profile_name()),
                None if private => builder.with_profile_name(crate::private::PROFILE),
                None => builder,
            }
        };
        #[cfg(not(windows))]
        let builder = {
            let p = self.proxy.clone();
            builder.with_on_page_load_handler(move |ev, url| {
                let loading = matches!(ev, wry::PageLoadEvent::Started);
                let _ = p.send_event(UserEvent::Page(id, PageEvent::Loading(loading)));
                let _ = p.send_event(UserEvent::Page(id, PageEvent::Url(url)));
            })
        };
        // A new webview numbers its navigations afresh: an old id would pass
        // for a redirect. And if it cannot be made, no navigation of it
        // takes the address bar's "the user asked" mark later.
        let fresh = |tabs: &mut crate::tabs::Tabs, asked: bool| {
            if let Some(t) = tabs.get_mut(id) {
                t.user_nav = None;
                t.user_nav_next &= asked;
            }
        };
        let view = match builder.build_as_child(&self.wins.current().window) {
            Ok(view) => view,
            Err(e) => {
                fresh(&mut self.win_mut().tabs, false);
                return Err(e);
            }
        };
        // A runtime without the options interface gives the default profile
        // without an error: a private or a container's tab must never load
        // there, so the view is dropped before its first navigation (#29).
        let right_profile = match container {
            Some(c) => crate::containers::is_in(&view, c),
            None => !private || native::is_private(&view),
        };
        if !right_profile {
            fresh(&mut self.win_mut().tabs, false);
            drop(view);
            return Err(wry::Error::Io(std::io::Error::other("the tab's own profile is not available")));
        }
        fresh(&mut self.win_mut().tabs, true);
        if private || container.is_some() {
            crate::settings::on_own_profile_view_created(self, &view);
        }
        let setup = |view: &WebView| -> wry::Result<()> {
            #[cfg(windows)]
            {
                native::harden_content(view)?;
                // The appearance is the profile's; given (only if it differs)
                // before the first page loads.
                crate::settings::give_appearance(view);
                native::attach_content_events(view, id, &self.proxy)?;
                native::attach_focus(view, move || UserEvent::ViewFocused(id), &self.proxy)?;
                native::attach_accelerators(view, Origin::Tab(id), &self.proxy)?;
                native::attach_downloads(view, u64::from(id), &self.proxy)?;
                // Without it a page's open question does not keep it awake.
                if let Err(e) = native::attach_permission_watch(view, id, &self.proxy) {
                    log!("tab {id}: permission requests are not seen: {e}");
                }
                // Without it the page's menu is WebView2's alone.
                let place = crate::page_menu::Place { tab: id, contained: container.is_some(), private };
                if let Err(e) = native::attach_page_menu(view, place, &self.proxy) {
                    log!("tab {id}: no entries of Taser's in the page's menu: {e}");
                }
                // A private tab that could not have autofill and password saving
                // switched off is not made (it would offer to keep what it is
                // shown); a normal tab still works, and the failure is logged.
                let (autofill, passwords) = self.settings.value.page_offers(private);
                if let Err(e) = native::apply_content_settings(view, autofill, passwords) {
                    if private {
                        return Err(e.into());
                    }
                    log!("tab {id}: the autofill and password settings were not applied: {e}");
                }
                // Global Privacy Control: a tab without it still works.
                if let Err(e) =
                    native::attach_privacy(view, id).and_then(|()| native::apply_gpc(view, id, self.settings.value.gpc))
                {
                    log!("tab {id}: no Global Privacy Control: {e}");
                }
            }
            match window {
                None => view.load_url(url),
                Some(ticket) => ticket
                    .adopt(view)
                    .then_some(())
                    .ok_or_else(|| wry::Error::Io(std::io::Error::other("WebView2 did not take the new window"))),
            }
        };
        // Before the first navigation, which `setup` starts.
        #[cfg(windows)]
        self.identity.apply(&view, handed);
        // No half-wired tab: without its events it would never update.
        setup(&view)?;
        if private {
            // What this webview downloads is private (a download event comes
            // after this, on the event loop).
            self.downloads.mark_private(u64::from(id));
        }
        if let Some(c) = container {
            self.downloads.mark_container(u64::from(id), c);
        }
        self.win_mut().views.push((id, view));
        if let Some(t) = self.win_mut().tabs.get_mut(id) {
            t.blank_tint = tint.is_some();
            // Set before the next render; the webview's own events come later.
            if handed {
                t.hand_over(!focused);
            }
        }
        // Profile-wide work that found no content webview at start. A private
        // window's and a container's pages are in no such profile, and have
        // no extensions.
        if !private && container.is_none() {
            crate::settings::on_view_created(self);
            crate::extensions::on_view_created(self);
        }
        if zoom != 100 {
            page_tools::set_zoom(self, id, page_tools::zoom_factor_of(zoom));
        }
        Ok(())
    }

    /// Builds the webview of settings tab `id`: the settings page in the UI
    /// profile, with the app's own shortcuts and failure reports and none of
    /// a content tab's hooks (no page events, history, privacy rewriting,
    /// downloads, extensions or zoom). Its page says `st-ready` when it has
    /// loaded and is drawn then (`settings`).
    fn create_settings_view(&mut self, id: TabId, focused: bool) -> wry::Result<()> {
        let start = ui::Start {
            bounds: self.content_bounds_of(id),
            background: blank_background(self.win().window.theme()),
            focused,
        };
        let view = ui::build_settings(
            &self.wins.current().window,
            &mut self.context,
            #[cfg(windows)]
            &self.environment,
            &self.proxy,
            id,
            start,
        )?;
        #[cfg(windows)]
        {
            native::attach_accelerators(&view, Origin::Tab(id), &self.proxy)?;
            native::attach_focus(&view, move || UserEvent::ViewFocused(id), &self.proxy)?;
            native::attach_presses(&view, id, &self.proxy);
            native::attach_process_failed(&view, Origin::Tab(id), &self.proxy)?;
        }
        self.win_mut().views.push((id, view));
        if let Some(t) = self.win_mut().tabs.get_mut(id) {
            t.loading = false;
        }
        Ok(())
    }

    /// Settings tab `id` is to show the web page `url` (typed in the address
    /// bar): the tab becomes a web tab and its settings webview is dropped.
    /// The caller makes the page's webview (`revive`). False, and nothing
    /// changes, for a tab that is not a settings tab.
    fn leave_settings_page(&mut self, id: TabId, url: &str) -> bool {
        if !self.win_mut().tabs.make_web(id, url) {
            return false;
        }
        self.zoom_by_default(id);
        if let Some(i) = self.win().views.iter().position(|(v, _)| *v == id) {
            let (_, view) = self.win_mut().views.remove(i);
            let _ = view.set_visible(false);
        }
        true
    }

    /// Shows the active tab (creating its webview if it has none yet).
    pub fn show_active(&mut self) {
        self.sync_visibility();
        self.win_mut().dirty = true;
    }

    /// Closes tab `id`. `remember`: whether Ctrl+Shift+T may bring it back,
    /// true for the user's own closes (button, Ctrl+W, middle click), false
    /// when the page closed itself (window.close()) and when the caller has
    /// remembered it already (`strip::close_beside`). The user's own closes
    /// leave a pinned tab alone: it has to be unpinned first.
    pub fn close_tab(&mut self, id: TabId, remember: bool) {
        if remember && self.win().tabs.get(id).is_some_and(|t| t.pinned()) {
            return;
        }
        let was_active = self.win().tabs.active();
        if remember && !self.win().private {
            self.closed.remember(&self.wins.current().tabs, id);
        }
        if self.wins.len() == 1
            && self.win().tabs.len() == 1
            && !self.win().tabs.has_spaces()
            && self.win().tabs.get(id).is_some()
            && !self.win().private
        {
            // Closing the last tab of the last window quits: the next start
            // brings that tab back.
            crate::session::save(self);
        }
        if !self.win_mut().tabs.close(id) {
            return;
        }
        crate::full_page::forget_view(self, id, None);
        crate::privacy::forget(id);
        native::forget_gpc(id);
        page_tools::forget_tab(id);
        crate::page_menu::forget_tab(id);
        crate::reader::forget(self, id);
        let view = self.win().views.iter().position(|(v, _)| *v == id).map(|i| self.win_mut().views.remove(i).1);
        match view {
            // A download on its way dies with its webview: this one stays,
            // hidden, until it ends (`downloads::park`).
            Some(view) if crate::downloads::keeps_view(self, id) => crate::downloads::park(self, id, view),
            view => {
                crate::downloads::forget_tab(self, id);
                if let Some(view) = view {
                    // Hide first so the removal never flashes; drop destroys the webview.
                    let _ = view.set_visible(false);
                    drop(view);
                }
            }
        }
        crate::downloads::on_tabs_closed(self);
        if self.win().shown == Some(id) {
            self.win_mut().shown = None;
        }
        self.fill();
        if self.win().tabs.is_empty() {
            // The window's last tab: the window closes, and with the last
            // window the program quits.
            self.close_window(self.wins.current_id());
            return;
        }
        self.sync_visibility();
        // Closing a background tab must not pull focus out of the page.
        if self.win().tabs.active() != was_active {
            self.win_mut().focus_pending = true;
        }
        self.win_mut().dirty = true;
    }

    /// Gives a workspace whose last tab went a new tab, without the keyboard:
    /// it goes only when the user deletes it, and its window with the window's
    /// own closing. Nothing in a window without workspaces.
    pub fn fill(&mut self) {
        let tabs = &self.win().tabs;
        if !tabs.is_empty() || !tabs.has_spaces() {
            return;
        }
        // The list's first tab is the active one.
        let id = self.add_tab(url::BLANK, Placement::End);
        if let Some(t) = self.win_mut().tabs.get_mut(id) {
            t.new_tab_page = true;
        }
    }

    pub fn activate(&mut self, id: TabId) {
        if self.win().tabs.active() != Some(id) && self.win_mut().tabs.activate(id) {
            self.sync_visibility();
            self.win_mut().focus_pending = true;
            self.win_mut().dirty = true;
        }
    }

    /// Shows the active tab's webview on top of the previously shown one, and
    /// its partner's beside it while they are a pair on screen (`split_view`).
    /// Hiding the old one costs ~12 ms in WebView2, so it is deferred to
    /// `flush`, after the new tab is visible and focused and the UI updated.
    /// Bounds are only kept current for the visible views; a view about to be
    /// shown is resized first, so it never appears at a stale size.
    pub(crate) fn sync_visibility(&mut self) {
        let want = self.win().tabs.active();
        let switched = want != self.win().shown;
        if switched {
            page_tools::on_switch(self, want);
            crate::overlay::close(self);
            crate::popup::close(self, false);
            crate::policy::on_switch(self);
        }
        // Asked after those: fullscreen or the "Customize" panel, just left or
        // closed, would have kept the pair off the screen.
        let panes = self.split_shown();
        if !switched && panes == self.win().panes {
            return;
        }
        let was = on_screen(self.win().shown, self.win().panes);
        let now = on_screen(want, panes);
        let mut made = Vec::new();
        for id in now.iter().copied() {
            let active = Some(id) == want;
            // A restored tab comes alive when it is first shown. If its webview
            // cannot be made, it is treated like a tab whose renderer failed: it
            // stays in the strip with its saved title and address, not loading,
            // over empty content (not closed, so nothing saved is lost).
            // Leaving the tab and coming back tries again. The keyboard is the
            // active tab's, so the pane beside it is made without it (one that
            // takes it later is handed back, `on_view_focused`).
            if self.view(id).is_none() {
                made.push(id);
                if let Err(e) = self.create_view(id, active && !self.views_unfocused, None) {
                    log!("cannot create the webview of tab {id}: {e}");
                    if let Some(t) = self.win_mut().tabs.get_mut(id) {
                        t.loading = false;
                    }
                    self.win_mut().dirty = true;
                }
            }
            if let Some(page) = self.view(id) {
                native::resume(page);
            }
        }
        // The partner first: the active tab is the one presented last.
        for id in now.iter().copied().rev() {
            if !was.contains(&id) || made.contains(&id) || (switched && panes.is_none()) {
                self.present(id);
            }
        }
        let rearranged = panes != self.win().panes;
        for id in was {
            if !now.contains(&id) {
                self.win_mut().to_hide.push(id);
            }
        }
        self.win_mut().to_hide.retain(|id| !now.contains(id));
        self.win_mut().shown = want;
        self.win_mut().panes = panes;
        // The UI webview takes or gives up the room behind the panes, and the
        // views that stay take their new places.
        if rearranged {
            self.layout();
        }
        // The notice goes back above the page now shown; a message line too,
        // unless the UI webview is under the pages (`page_tools::raise_notice`).
        if self.win().fullscreen.notice_up() {
            page_tools::raise_notice(self);
        } else {
            crate::overlay::raise(self);
            crate::popup::raise(self);
        }
        // The extensions' button follows the tab: a container has none.
        crate::ext_ui::sync_button(self);
    }

    /// Hides views that were left visible behind the active one. One whose
    /// full-page screenshot is being drawn waits: the engine draws no hidden
    /// view.
    pub fn hide_stale(&mut self) {
        for id in std::mem::take(&mut self.win_mut().to_hide) {
            if self.full_pages.is_drawing(id) {
                self.win_mut().to_hide.push(id);
            } else if Some(id) != self.win().shown
                && !self.win().panes.is_some_and(|p| p.holds(id))
                && let Some(v) = self.shown_view(id)
            {
                let _ = v.set_visible(false);
            }
        }
    }

    /// Whether Taser is the foreground window (not some other program).
    /// The self-test can fix the answer with `foreground`.
    pub fn in_front(&self) -> bool {
        #[cfg(feature = "selftest")]
        if let Some(fg) = self.foreground {
            return fg;
        }
        crate::native::is_foreground(&self.win().window)
    }

    /// Brings the current window in front of other programs'. The self-test
    /// only notes that it was asked: where Windows refuses the foreground, tao
    /// takes it with a synthetic Alt press, which would reach the desktop.
    pub fn bring_to_front(&mut self) {
        #[cfg(feature = "selftest")]
        {
            self.brought_forward = Some(self.win_id());
        }
        #[cfg(not(feature = "selftest"))]
        self.win().window.set_focus();
    }

    pub fn focus_after_switch(&self) {
        let blank = self.win().tabs.active().and_then(|id| self.win().tabs.get(id)).is_some_and(|t| t.is_blank());
        // In fullscreen the strip is hidden: focus stays with the page.
        if blank && !self.win().fullscreen.on() {
            self.focus_address();
        } else if let Some(v) = self.active_view() {
            self.focus_view(v);
        }
    }

    fn focus_address(&self) {
        self.focus_strip();
        let _ = self.win().ui.evaluate_script("xb.focusAddress()");
    }

    pub fn layout(&self) {
        let size = self.size();
        let side = self.side();
        let full = self.win().fullscreen.on();
        let notice = self.win().fullscreen.notice_up();
        // With the tab column or two panes the UI webview covers the window
        // behind the pages, so it goes under everything before it takes that
        // room. Only the fullscreen notice is above a page
        // (`page_tools::raise_notice`).
        let pair = self.split_shown();
        let covers = side > 0.0 || pair.is_some();
        if covers && !(full && notice) {
            native::lower(&self.win().ui);
        }
        // While fullscreen the UI webview is hidden, or shown only as the
        // notice band; else it is the strip, with a line below it while a
        // message is up, or with the tab column or two panes the whole window.
        let ui = match (full, notice) {
            (true, true) => notice_rect(size),
            (false, true) if !covers => message_rect(size, self.top_rows()),
            _ => ui_rect(size, covers, self.top_rows()),
        };
        let _ = self.win().ui.set_bounds(ui);
        let ids = match pair {
            Some(p) => [Some(p.left), Some(p.right)],
            None => [self.win().tabs.active(), None],
        };
        for id in ids.into_iter().flatten() {
            if let Some(v) = self.shown_view(id) {
                let _ = v.set_bounds(self.content_bounds_of(id));
            }
        }
    }

    pub fn mark_dirty(&mut self) {
        self.win_mut().dirty = true;
    }

    /// Every strip has something new to show (the Web Store's progress).
    pub fn mark_all_dirty(&mut self) {
        for (_, w) in self.wins.iter_mut() {
            w.dirty = true;
        }
    }

    /// Deletes all history, or with `since` (seconds since the epoch) the
    /// visits from then on, and the site icons the new tab page kept with them
    /// (one entry's deletion leaves its icon). Icons have no time of their
    /// own: all of them go either way, and come back with the next visit. The
    /// file work is queued behind each one's load, as `History::clear` and
    /// `SiteIcons::clear` have it.
    pub fn clear_history(&mut self, since: Option<u64>) -> bool {
        // An import under way must not bring history back.
        crate::import::on_history_cleared(self);
        self.icons.clear();
        match since {
            Some(start) => self.history.clear_since(start),
            None => {
                self.history.clear();
                true
            }
        }
    }

    /// End of an event-loop pass. A tab switch has already put the new view
    /// on screen; the slower follow-up work happens here, in order of
    /// visibility: push state to the UI, move keyboard focus, then hide the
    /// previously shown view(s).
    pub fn flush(&mut self) {
        // Each window's own part, then what is the profile's.
        let keep = self.wins.current_id();
        for id in self.wins.ids() {
            if self.wins.select(id) {
                self.flush_window();
            }
        }
        self.wins.select(keep);
        self.end_walks();
        crate::shortcut_page::check(self);
        crate::session::save_if_due(self);
        self.history.flush_if_due(std::time::Instant::now());
        self.icons.flush_if_due(std::time::Instant::now());
        crate::downloads::tick(self);
        // After the windows: the views that were left behind are hidden now.
        crate::sleep::tick(self, std::time::Instant::now());
        crate::tab_release::tick(self, std::time::Instant::now());
        // However the load got merged (`HistoryLoaded`, or a flush that
        // polled first), a list or suggestions shown meanwhile lacked the file.
        let history_merged = self.history.take_merged();
        let bookmarks_merged = self.bookmarks.poll();
        let icons_merged = self.icons.take_redraw();
        if history_merged {
            self.each_window(crate::overlay::refresh);
        }
        // The new tab pages shown meanwhile lacked them too.
        if history_merged || bookmarks_merged || icons_merged {
            crate::newtab::refresh(self);
        }
        // (The star the same way: `bookmarks::sync_star` takes the file.)
        self.each_window(crate::bookmarks::sync_star);
        // After `flush_window`: the page has the row before what goes in it.
        self.each_window(crate::bookmarks::sync_bar);
    }

    /// `flush` for the current window.
    fn flush_window(&mut self) {
        if self.win().dirty {
            self.update_title();
            let tabs = &self.win().tabs;
            crate::page_menu::note_pins(tabs.ids().filter_map(|id| tabs.get(id)).map(|t| (t.id, t.pinned())));
            // Whatever the strip shows may be session state; identical
            // saves are skipped (see `store`).
            self.persist.changed();
        }
        // Whether or not the strip is up: the page and the popups are placed
        // from the rows too.
        self.sync_rows();
        crate::customize::keep(self);
        // A window made narrow or wide enough, in or out of fullscreen, or with
        // the "Customize" panel up or gone, loses or gets its second pane.
        if self.split_shown() != self.win().panes {
            self.sync_visibility();
        }
        if self.win().ui_ready {
            self.send_side();
            self.send_split();
            self.sync_toolbar();
            self.send_wall();
            self.send_customize();
        }
        self.place_new_tabs();
        if self.win().dirty && self.win().ui_ready {
            self.win_mut().dirty = false;
            let js = format!(
                "{};xb.render({},{},{},{});{};{}",
                crate::keymap::keys_js("xb"),
                self.win().tabs.render_json(),
                self.win().window.is_maximized(),
                self.settings.value.default_zoom.percent(),
                self.containers.strip_json(),
                crate::policy::render_js(self),
                crate::webstore::render_js(self)
            );
            if self.win().ui.evaluate_script(&js).is_ok() {
                self.win_mut().tabs.icons_sent();
            }
        }
        // A list or panel that is up now was opened after the switch that asked
        // for this (the switch closed what was up before), by a command handled
        // in the same pass of the loop: it keeps the keyboard, as moving it now
        // would close it. Closing it places the keyboard again.
        let pending = std::mem::take(&mut self.win_mut().focus_pending);
        if pending && !self.win().overlay.mode.owns_keyboard() {
            self.focus_after_switch();
        }
        self.hide_stale();
        crate::full_page::restore_owed(self);
    }

    /// Tells the current window's strip its tab column (`xb.side`: its width,
    /// whether it is folded, and the widest this window has room for), when
    /// that is not what it was last told. Before the state, which is drawn to
    /// it.
    fn send_side(&mut self) {
        let width = self.side();
        let side = if width > 0.0 {
            let widest = side_width(self.size().width, true, false, SIDE_MAX);
            (width, self.settings.value.side_collapsed, widest)
        } else {
            (0.0, false, 0.0)
        };
        let (width, collapsed, widest) = side;
        if self.win().side_sent != Some(side)
            && self.win().ui.evaluate_script(&format!("xb.side({width},{collapsed},{widest})")).is_ok()
        {
            self.win_mut().side_sent = Some(side);
        }
    }

    /// What the current window's strip shows behind the tabs and toolbar:
    /// nothing in a private window (which keeps its own marks), in
    /// fullscreen (no strip), or with the setting off.
    pub fn strip_backdrop(&self) -> Option<Backdrop> {
        let choice = &self.settings.value.newtab;
        if !choice.behind_tabs || self.win().private || self.win().fullscreen.on() {
            return None;
        }
        self.settings.new_tab.backdrop(choice)
    }

    /// Tells the current window's strip what to wear (`xb.wall`: the image's
    /// address on `xb.ui` and the window's height, which it is laid over),
    /// when that is not what it was last told.
    fn send_wall(&mut self) {
        let shown = self.strip_backdrop();
        let height = if shown.is_some() { self.size().height } else { 0.0 };
        if self.win().wall_sent == Some((shown, height)) {
            return;
        }
        // (A JSON string or null is JavaScript's.)
        let src = serde_json::json!(shown.map(Backdrop::src));
        if self.win().ui.evaluate_script(&format!("xb.wall({src},{height})")).is_ok() {
            self.win_mut().wall_sent = Some((shown, height));
        }
    }

    /// Tells the current window's strip whether to show the "Customize"
    /// button (beside a new tab page only) and whether its panel is open.
    fn send_customize(&mut self) {
        let shown = crate::customize::target(self).is_some() && !self.win().fullscreen.on();
        let told = (shown, crate::customize::up(self));
        if self.win().customize_sent != Some(told)
            && self.win().ui.evaluate_script(&format!("xb.customize({},{})", told.0, told.1)).is_ok()
        {
            self.win_mut().customize_sent = Some(told);
        }
    }

    /// Tells the current window's blank tabs on screen where they sit in the
    /// window, so that the picture behind them continues the strip's. A pane
    /// of a split view is not told: the page sizes the picture to its own
    /// right and bottom edges, which are not the window's there, so it draws
    /// it for itself.
    fn place_new_tabs(&self) {
        let pair = self.split_shown();
        let shown = match pair {
            Some(pair) => [Some(pair.left), Some(pair.right)],
            None => [self.win().tabs.active(), None],
        };
        let place = if pair.is_none() && self.strip_backdrop().is_some() {
            [self.side(), self.top_rows().height(), self.win().window.scale_factor()]
        } else {
            [0.0; 3]
        };
        let told = place.map(f64::to_bits);
        for id in shown.into_iter().flatten() {
            let tab = self.win().tabs.get(id).filter(|t| crate::newtab::shows_new_tab(t));
            if let Some(tab) = tab
                && tab.new_tab_placed.get() != told
                && let Some(view) = self.view(id)
                && view.evaluate_script(&crate::newtab::place_script(place)).is_ok()
            {
                tab.new_tab_placed.set(told);
            }
        }
    }

    /// Lays the current window out again when its rows have changed, closing
    /// what hangs under the old ones, and tells the strip their heights.
    fn sync_rows(&mut self) {
        let rows = self.top_rows();
        if self.win().laid_rows != Some(rows) {
            crate::overlay::on_rows_changed(self);
            crate::popup::on_rows_changed(self);
            self.win_mut().laid_rows = Some(rows);
            self.layout();
        }
        let compact = self.settings.value.density == crate::settings::Density::Compact;
        if self.win().rows_sent != Some((rows, compact))
            && self
                .win()
                .ui
                .evaluate_script(&format!("xb.rows({},{},{},{compact})", rows.tabs, rows.toolbar, rows.bar))
                .is_ok()
        {
            self.win_mut().rows_sent = Some((rows, compact));
        }
    }

    /// Tells the current window's strip how its toolbar is chosen, when that
    /// has changed, and shows or hides the buttons that also come and go.
    fn sync_toolbar(&mut self) {
        let toolbar = self.settings.value.toolbar;
        if self.win().toolbar_sent != Some(toolbar) && self.win().ui.evaluate_script(&toolbar.strip_script()).is_ok() {
            self.win_mut().toolbar_sent = Some(toolbar);
            crate::ext_ui::sync_button(self);
            crate::downloads::sync_ui(self);
        }
    }

    /// Window caption (taskbar, Alt+Tab) follows the active tab.
    fn update_title(&mut self) {
        let active = self.win().tabs.active().and_then(|id| self.win().tabs.get(id));
        let title = crate::tabs::window_title(active, self.win().private);
        if title != self.win().title {
            self.win().window.set_title(&title);
            self.win_mut().title = title;
            #[cfg(feature = "selftest")]
            {
                self.win_mut().title_sets += 1;
            }
        }
    }

    /// Loads the strip again. It has no state of its own: it says `ready` and
    /// gets the current state drawn again. The overlay goes with it (made
    /// again on next use), as its page may be what failed, or what must read
    /// its text anew (a language change). The overlay and `ui_ready` are reset
    /// either way; the `Err` says the strip itself was not asked to load.
    pub fn reload_ui(&mut self) -> wry::Result<()> {
        self.win_mut().ui_ready = false;
        self.win_mut().dirty = true;
        crate::overlay::on_ui_failed(self);
        self.win().ui.reload()
    }

    fn on_process_failed(&mut self, origin: Origin, failure: Failure) {
        match (failure, origin) {
            // Every webview reports it; the first report decides.
            (Failure::Browser, _) => {
                if self.fatal.is_none() && !self.quit {
                    // The WebView2 browser process died under us.
                    self.fatal = Some(crate::exit_log::Fatal::BrowserDied);
                }
                self.quit = true;
            }
            // A window's UI has no state of its own: reload it; it sends
            // `ready` again and gets the current state re-rendered. Unless it
            // keeps failing: then that window is given up, or the whole app
            // when it is the last one, instead of reloading forever.
            (_, Origin::Win(win)) => {
                if ui_failed_too_often(&mut self.win_mut().ui_failures, std::time::Instant::now()) {
                    if self.wins.len() > 1 {
                        log!("the strip of window {win} keeps failing: the window is closed");
                        self.close_window(win);
                        return;
                    }
                    if self.fatal.is_none() && !self.quit {
                        // The UI renderer keeps dying or hanging, so reloading it is futile.
                        self.fatal = Some(crate::exit_log::Fatal::UiFailed);
                    }
                    self.quit = true;
                    return;
                }
                let _ = self.reload_ui();
            }
            // A dead page leaves the tab empty (WebView2's own error page is
            // off, and a dead renderer cannot be given Taser's); the
            // indicator offers the reload. The tab stays, but must not keep
            // spinning, nor keep the screen.
            (_, Origin::Tab(id)) => {
                if let Some(t) = self.win_mut().tabs.get_mut(id) {
                    t.loading = false;
                    self.win_mut().dirty = true;
                }
                page_tools::on_page_failed(self, id);
                // A settings page that was waiting for keys no longer is.
                self.settings.key_edit.forget(id);
                // One that only hangs may still answer: that has a time limit.
                if failure == Failure::RendererExited {
                    crate::full_page::forget_view(self, id, Some(crate::full_page::Target::Page));
                }
                crate::policy::on_page_failed(self, id, failure);
                // The user reloaded a page that hung (`reload_tab`).
                if failure == Failure::RendererExited {
                    match self.policy.take_reloading(id) {
                        Some(Some(url)) => {
                            self.load_given(id, url);
                        }
                        Some(None) => self.reload_tab(id),
                        None => {}
                    }
                }
            }
            // The page under the reader view is not what failed.
            (_, Origin::Reader(id)) => crate::reader::on_failed(self, id),
        }
    }

    /// Runs an event: for the window it belongs to (`route`), which `win()`
    /// is while it runs. An event for a window or tab that is gone is
    /// dropped.
    pub fn handle(&mut self, event: UserEvent) {
        if !self.select_for(&event) {
            return;
        }
        match event {
            UserEvent::Ui(_, cmd) => self.on_ui(cmd),
            UserEvent::SettingsPage(tab, cmd) => {
                let updates = matches!(cmd, crate::settings::SettingsCmd::Updates(_));
                crate::settings::on_command(self, tab, cmd);
                // "Check for new versions" takes the dot with it, and off
                // it stops an update under way.
                if updates {
                    crate::update::page::on_switch(self);
                }
            }
            UserEvent::SiteList(done) => crate::site_list::on_done(self, done),
            UserEvent::Shortcut(origin, sc) => self.on_view_shortcut(origin, sc),
            UserEvent::KeyCaptured(origin, chord) => crate::shortcut_page::on_captured(self, origin, chord),
            UserEvent::Page(id, ev) => self.on_page(id, ev),
            UserEvent::Reader(id, ev) => crate::reader::on_event(self, id, ev),
            UserEvent::ViewFocused(id) => self.on_view_focused(id),
            UserEvent::ViewPressed(id) => self.on_view_pressed(id),
            UserEvent::StripFocused(_) => self.on_strip_focused(),
            UserEvent::OverlayFocused(_) => self.on_overlay_focused(),
            UserEvent::OpenTab { opener, url, background, window } => {
                // Checked where it is raised too; over-long URLs are refused, not cut.
                // A ticket not used here is dropped, which refuses the request.
                // (The self-test stands in for an opener that closed while the request waited.)
                #[cfg(feature = "selftest")]
                let opener_gone = native::take_refuse_next_window();
                #[cfg(not(feature = "selftest"))]
                let opener_gone = false;
                // An empty window is of use only to the page that fills it: one
                // that could not be held opens no tab.
                let may_open = crate::url::is_tab_url(&url) || (url == url::BLANK && window.is_some());
                if !opener_gone && self.win().tabs.get(opener).is_some() && may_open {
                    // In the opener's container: its page stays in its session.
                    let container = self.win().tabs.get(opener).and_then(|t| t.container);
                    // Only the page in front may bring a tab to the front:
                    // one beside it, or out of sight, must not take what the
                    // user is typing. A press on such a pane reaches the app
                    // first and makes it the active one (`on_view_pressed`).
                    let background = background || self.win().tabs.active() != Some(opener);
                    let _ = self.open_tab_in(&url, Placement::OpenedBy(opener), !background, container, window);
                    if !background && let Some(v) = self.active_view() {
                        self.focus_view(v);
                    }
                }
            }
            UserEvent::ProcessFailed { origin, failure } => self.on_process_failed(origin, failure),
            UserEvent::NoticeTimeout(_, generation) => page_tools::on_notice_timeout(self, generation),
            UserEvent::Pip(_, outcome) => crate::pip::on_outcome(self, outcome),
            UserEvent::Screenshot(_, saved) => crate::screenshot::on_saved(self, saved),
            UserEvent::NavHistory(_, answer) => crate::nav_list::on_answer(self, answer),
            UserEvent::FullPage(event) => crate::full_page::on_event(self, event),
            UserEvent::FolderLooked { look, dir, there } => crate::settings::on_folder_looked(self, look, dir, there),
            UserEvent::NewTabPicture(event) => crate::newtab_look::on_picture(self, event),
            // Only a wake-up: `flush`, at the end of this pass, merges the
            // load and redraws what it changes.
            // (The star the same way: `bookmarks::sync_star` takes the file.)
            UserEvent::BookmarksLoaded | UserEvent::IconsLoaded => {}
            // An import may be waiting for the file (`import::pump`).
            UserEvent::HistoryLoaded => crate::import::pump(self),
            UserEvent::Import(event) => crate::import::on_event(self, *event),
            UserEvent::ContainerCleared(id, ok) => crate::containers::cleared(self, id, ok),
            UserEvent::PasswordsDeleted(ok) => crate::settings::on_passwords_deleted(self, ok),
            UserEvent::Download(ev) => crate::downloads::on_event(self, ev),
            UserEvent::SaveAs(ev) => crate::downloads::on_save_event(self, ev),
            UserEvent::Extension(ev) => {
                crate::extensions::on_event(self, ev);
                crate::webstore::after_extension_event(self);
                crate::import::pump(self);
                crate::ext_ui::on_changed(self);
            }
            UserEvent::Policy(tab, ev) => crate::policy::on_event(self, tab, ev),
            UserEvent::PageMenu(tab, action, url) => crate::page_menu::on_choice(self, tab, action, url),
            UserEvent::ExtTimeout(op) => crate::ext_ui::on_command(self, crate::ext_ui::ExtCmd::Timeout(op)),
            UserEvent::OpenFromOtherInstance(url) => {
                let blank = url.is_none();
                if let Some(url) = url
                    && crate::url::is_tab_url(&url)
                    && self.handovers.fresh(&url, std::time::Instant::now())
                {
                    // Into the normal window focused last, never a private one
                    // (its page would be a private tab, and an address from
                    // another program is not private); with none left, a new
                    // window takes it.
                    match self.wins.focused_where(|w| !w.private) {
                        Some(id) => {
                            self.wins.select(id);
                            // The strip (and the new tab in it) must be on screen.
                            if self.win().fullscreen.on() {
                                page_tools::leave_fullscreen(self);
                            }
                            if self.open_tab(&url, Placement::End, true).is_ok() {
                                self.win_mut().focus_pending = true;
                            }
                        }
                        None => {
                            let new = NewWindow { url: Some(url), ..NewWindow::default() };
                            if !self.request_window(new) {
                                log!("no new window for an address from another program: {MAX_WINDOWS} are open");
                            }
                        }
                    }
                }
                if let Some(id) = self.wins.focused_where(|w| !w.private) {
                    self.wins.select(id);
                }
                // A start with no address gets a blank window, as Ctrl+N makes,
                // which comes to the front itself. When none is made (the app
                // is still starting, a double click, `MAX_WINDOWS` are open),
                // the window used last comes forward instead.
                let asked = blank
                    && self.win().ui_ready
                    && self.handovers.fresh("", std::time::Instant::now())
                    && self.request_window(NewWindow { to_front: true, ..NewWindow::default() });
                if !asked {
                    crate::instance::bring_forward(&self.win().window);
                }
            }
            UserEvent::Store(ev) => crate::webstore::on_event(self, ev),
            UserEvent::StoreInstalled { id, result } => crate::webstore::on_installed(self, &id, &result),
            UserEvent::UpdateTimer => {
                crate::webstore::on_update_timer(self);
                crate::update::on_timer(self);
            }
            UserEvent::Update(ev) => crate::update::on_event(self, ev),
            #[cfg(feature = "selftest")]
            UserEvent::Test(step) => crate::selftest::step(self, step),
        }
    }

    fn on_ui(&mut self, cmd: UiCommand) {
        match cmd {
            UiCommand::Ready => {
                self.win_mut().ui_ready = true;
                // A strip just loaded knows nothing of the column.
                self.win_mut().side_sent = None;
                self.win_mut().split_sent = None;
                self.win_mut().rows_sent = None;
                self.win_mut().toolbar_sent = None;
                self.win_mut().wall_sent = None;
                self.win_mut().customize_sent = None;
                self.win_mut().bar.redraw();
                // Read in the background, ready before the first suggestion.
                let proxy = self.proxy.clone();
                self.history.on_loaded(move || {
                    let _ = proxy.send_event(UserEvent::HistoryLoaded);
                });
                self.history.preload();
                // The icons of the new tab page's tiles, the same way.
                let proxy = self.proxy.clone();
                self.icons.on_loaded(move || {
                    let _ = proxy.send_event(UserEvent::IconsLoaded);
                });
                self.icons.preload();
                // The bookmarks too (for the star; a few ms, but off this thread).
                let proxy = self.proxy.clone();
                self.bookmarks.preload(move || {
                    let _ = proxy.send_event(UserEvent::BookmarksLoaded);
                });
                crate::bookmarks::on_ui_ready(self);
                self.win_mut().dirty = true;
                // A (re)loaded UI has no icons yet.
                self.win_mut().tabs.resend_icons();
                crate::downloads::sync_ui(self);
                crate::private::sync_ui(self);
                crate::timing::mark("ui-ready");
                crate::extensions::on_ui_ready(self);
                crate::ext_ui::on_ui_ready(self);
                crate::update::page::sync_ui(self);
                if crate::timing::quit_when_ready() {
                    self.quit = true;
                }
                if !self.win().fullscreen.on()
                    && self.win().tabs.active().and_then(|id| self.win().tabs.get(id)).is_some_and(|t| t.is_blank())
                {
                    self.focus_address();
                }
            }
            UiCommand::NewTab => {
                self.new_blank_tab();
            }
            UiCommand::CloseTab(id) => self.close_tab(id, true),
            UiCommand::Activate(id) => {
                // The user's own pick: what its page did before is forgotten.
                self.win_mut().tabs.forget_grabs(id);
                self.activate(id);
            }
            UiCommand::Navigate(text) => self.navigate(&text),
            UiCommand::NavigateTab(text) => self.navigate_new_tab(&text, true, self.active_container()),
            UiCommand::Back => self.go_back(),
            UiCommand::Forward => self.go_forward(),
            UiCommand::Reload => self.reload_active(),
            UiCommand::Home => self.go_home(),
            UiCommand::Stop => {
                // The tab's own view: a reader view over it has nothing to stop.
                if let Some(v) = self.win().tabs.active().and_then(|id| self.view(id)) {
                    native::stop(v);
                }
            }
            UiCommand::Minimize => self.win().window.set_minimized(true),
            UiCommand::ToggleMaximize => {
                self.win().window.set_maximized(!self.win().window.is_maximized());
                self.win_mut().dirty = true;
            }
            UiCommand::CloseWindow => crate::close_ask::request(self, crate::close_ask::Closing::Window),
            UiCommand::DragWindow => {
                let _ = self.win().window.drag_window();
            }
            UiCommand::ResizeTop(edge) => {
                if !self.win().window.is_maximized() {
                    let dir = match edge {
                        TopEdge::Left => ResizeDirection::NorthWest,
                        TopEdge::Middle => ResizeDirection::North,
                        TopEdge::Right => ResizeDirection::NorthEast,
                    };
                    let _ = self.win().window.drag_resize_window(dir);
                }
            }
            UiCommand::FocusContent => {
                if let Some(v) = self.active_view() {
                    self.focus_view(v);
                }
            }
            UiCommand::Strip(cmd) => strip::on_command(self, cmd),
            UiCommand::Side(cmd) => crate::settings::on_side_command(self, cmd),
            UiCommand::Group(cmd) => crate::tab_groups::on_command(self, cmd),
            UiCommand::Space(cmd) => crate::workspaces::on_command(self, cmd),
            UiCommand::Page(cmd) => page_tools::on_command(self, cmd),
            UiCommand::Overlay(cmd) => crate::overlay::on_command(self, cmd),
            UiCommand::Bookmark(cmd) => crate::bookmarks::on_command(self, cmd),
            UiCommand::Menu(cmd) => crate::menu::on_command(self, cmd),
            UiCommand::Launch(cmd) => crate::policy::on_command(self, cmd),
            UiCommand::CloseAsk(cmd) => crate::close_ask::on_command(self, cmd),
            UiCommand::Store(cmd) => crate::webstore::on_command(self, cmd),
            UiCommand::Ext(cmd) => crate::ext_ui::on_command(self, cmd),
            UiCommand::Site(cmd) => crate::site_info::on_command(self, cmd),
            UiCommand::Update(cmd) => crate::update::page::on_command(self, cmd),
            UiCommand::Downloads(cmd) => crate::downloads::on_command(self, cmd),
            UiCommand::Customize(cmd) => crate::customize::on_command(self, cmd),
        }
    }

    pub(crate) fn on_shortcut(&mut self, sc: Shortcut) {
        match sc {
            Shortcut::NewTab => {
                self.new_blank_tab();
            }
            Shortcut::NewWindow => self.new_window(),
            Shortcut::PrivateWindow => self.new_private_window(),
            // The quit path saves every window (`session::save_at_exit`).
            Shortcut::Quit => crate::close_ask::request(self, crate::close_ask::Closing::Quit),
            Shortcut::SplitView => self.toggle_split(),
            Shortcut::OtherPane => self.focus_other_pane(),
            Shortcut::NextSpace => crate::workspaces::step(self, 1),
            Shortcut::PrevSpace => crate::workspaces::step(self, -1),
            Shortcut::CloseTab => {
                if let Some(id) = self.win().tabs.active() {
                    self.close_tab(id, true);
                }
            }
            Shortcut::FocusAddress => {
                // The address bar is in the strip: fullscreen gives way first.
                if self.win().fullscreen.on() {
                    page_tools::leave_fullscreen(self);
                }
                self.focus_address();
            }
            Shortcut::FocusSearch => {
                if self.win().fullscreen.on() {
                    page_tools::leave_fullscreen(self);
                }
                // Rows for the text that goes away do not stay up.
                if self.win().overlay.mode == crate::overlay::Mode::Suggest {
                    crate::overlay::close(self);
                }
                self.focus_strip();
                let _ = self.win().ui.evaluate_script("xb.focusSearch()");
            }
            Shortcut::Reload => self.reload_active(),
            Shortcut::HardReload => self.reload_active_past_cache(),
            Shortcut::ClearData => crate::settings::open(self, Some(crate::settings::Section::Privacy)),
            Shortcut::NextTab => self.cycle_tab(1),
            Shortcut::PrevTab => self.cycle_tab(-1),
            Shortcut::CtrlTab { reverse } => self.ctrl_tab(reverse),
            Shortcut::Back => self.go_back(),
            Shortcut::Forward => self.go_forward(),
            Shortcut::Reader => crate::reader::toggle(self),
            Shortcut::Tab(key) => strip::on_key(self, key),
            Shortcut::Page(key) => page_tools::on_key(self, key),
            Shortcut::History => crate::overlay::toggle_history(self),
            Shortcut::Bookmark(key) => crate::bookmarks::on_key(self, key),
            Shortcut::Menu => crate::menu::toggle(self),
            Shortcut::Downloads => crate::downloads::toggle(self),
            Shortcut::PictureInPicture => crate::pip::toggle(self),
            Shortcut::Screenshot => crate::screenshot::take(self),
        }
    }

    /// Activates the tab `step` places along the strip.
    fn cycle_tab(&mut self, step: isize) {
        if let Some(id) = self.win().tabs.cycle(step) {
            self.activate(id);
        }
    }

    /// Ctrl+Tab: the tab used before this one, further back with each press,
    /// when the setting says so (`Tabs::walk`), else along the strip.
    fn ctrl_tab(&mut self, reverse: bool) {
        if !self.settings.value.ctrl_tab_recent {
            self.cycle_tab(if reverse { -1 } else { 1 });
        } else if self.win_mut().tabs.walk(reverse).is_some() {
            self.sync_visibility();
            self.win_mut().focus_pending = true;
            self.win_mut().dirty = true;
        }
    }

    fn walking(&self) -> bool {
        self.wins.iter().any(|(_, w)| w.tabs.walking())
    }

    /// Whether a modifier of the keys that walk the tabs is still down (Ctrl,
    /// unless the user chose other keys).
    fn walk_held(&self) -> bool {
        #[cfg(feature = "selftest")]
        if let Some(held) = self.ctrl {
            return held;
        }
        let (ctrl, alt) = self.settings.value.shortcuts.walk_mods();
        (ctrl && native::ctrl_down()) || (alt && native::alt_down())
    }

    /// Ends the Ctrl+Tab walks once Ctrl is up. No event is waited for: a
    /// key-up goes to whatever has the keyboard by then, which may be another
    /// app or a page just made. `walk_due` has the loop look instead.
    fn end_walks(&mut self) {
        if !self.walking() || self.walk_held() {
            return;
        }
        for (_, w) in self.wins.iter_mut() {
            w.tabs.commit_walk();
        }
    }

    /// While Ctrl+Tab is walking: when to look at Ctrl again.
    pub fn walk_due(&self, now: Instant) -> Option<Instant> {
        self.walking().then(|| now + CTRL_POLL)
    }

    fn on_page(&mut self, id: TabId, ev: PageEvent) {
        crate::policy::on_page(self, id, &ev);
        // Before the tab takes the event in: the reader compares addresses.
        crate::reader::on_page(self, id, &ev);
        if let PageEvent::CloseRequested = ev {
            // The page's own window.close(): not something to reopen. A window
            // the user is looking at that closes itself (a finished sign-in)
            // gives the screen back to the page that opened it, not to the
            // tab next to it.
            let back_to = self
                .win()
                .tabs
                .get(id)
                .filter(|_| self.win().tabs.active() == Some(id))
                .and_then(|t| t.opener)
                .filter(|&o| o != id)
                // (Moved to another workspace since: it is not brought back.)
                .filter(|&o| self.win().tabs.index_of(o).is_some());
            if let Some(opener) = back_to {
                self.win_mut().tabs.activate(opener);
                self.win_mut().focus_pending = true;
            }
            self.close_tab(id, false);
            return;
        }
        match ev {
            PageEvent::Favicon { icon, site } => {
                // Kept for the new tab page, except from a private window.
                if let Some(icon) = &icon {
                    let private = self.win().private;
                    self.icons.record(private, &site, icon);
                }
                if self.win_mut().tabs.set_favicon(id, icon) {
                    self.win_mut().dirty = true;
                }
                return;
            }
            PageEvent::BlankWritten => return self.untint(id),
            PageEvent::Zoom(factor) => return page_tools::on_zoom(self, id, factor),
            PageEvent::Fullscreen(on) => return page_tools::on_page_fullscreen(self, id, on),
            PageEvent::Navigating { nav, user } => {
                if let Some(tab) = self.win_mut().tabs.get_mut(id) {
                    // Address bar and suggestions go through `load_url`, which
                    // WebView2 never calls user-initiated: `user_nav_next` says so.
                    let asked = std::mem::take(&mut tab.user_nav_next);
                    if user || asked {
                        tab.user_nav = Some(nav);
                    } else if tab.user_nav != Some(nav) {
                        // A redirect keeps its id (and who started it).
                        tab.user_nav = None;
                    }
                }
                return;
            }
            PageEvent::Rewrite { url, nav } => {
                let Some(tab) = self.win_mut().tabs.get_mut(id) else { return };
                // The address loaded in its place is the same visit: it is
                // the user's if the stopped navigation was.
                tab.user_nav_next = tab.user_nav == Some(nav);
                // `tab.url` stays: only a page or a redirect gets here (the
                // app's own loads are rewritten before they start), and until
                // the new address commits, the page shown is still the old
                // one. It must not stand under a name it picked. (After a
                // redirect of a typed address, the bar may still have that one.)
                tab.loading = true;
                self.win_mut().dirty = true;
                if let Some(v) = self.view(id)
                    && v.load_url(&url).is_err()
                    && let Some(tab) = self.win_mut().tabs.get_mut(id)
                {
                    tab.user_nav_next = false;
                    tab.loading = false;
                }
                return;
            }
            PageEvent::Visited { url, title, nav } => {
                let Some(tab) = self.win_mut().tabs.get_mut(id) else { return };
                let user = tab.user_nav == Some(nav);
                tab.page_url = crate::url::cap_url(&url);
                // A private window leaves no history.
                if self.win().private {
                    return;
                }
                return self.history.record(&url, &title, user);
            }
            PageEvent::PermissionAsked => {
                if let Some(tab) = self.win_mut().tabs.get_mut(id) {
                    tab.asked_permission = true;
                }
                return;
            }
            PageEvent::SleepRefused => {
                if let Some(tab) = self.win_mut().tabs.get_mut(id) {
                    crate::sleep::refused(tab, Instant::now());
                }
                return;
            }
            PageEvent::SleepCheck(list) => {
                return crate::sleep::checked(self, id, list.as_deref(), Instant::now());
            }
            PageEvent::ReleaseCheck(scroll) => {
                return crate::tab_release::answered(self, id, scroll, Instant::now());
            }
            // (Not the Extensions page: it is about the browser, not this
            // page, and its own removal loads pages, see `ext_ui::close_pages`.)
            PageEvent::Loading(true)
                if self.win().tabs.active() == Some(id)
                    && !matches!(
                        self.win().overlay.mode,
                        // A page cannot take the close question away either.
                        // The "Customize" panel is opened beside a new tab
                        // page whose blank load is still on its way; a real
                        // page closes it (`customize::keep`).
                        // The workspaces panel is about the window, and is up
                        // for a new one's name while its tab loads.
                        crate::overlay::Mode::Extensions
                            | crate::overlay::Mode::CloseAsk
                            | crate::overlay::Mode::Customize
                            | crate::overlay::Mode::Workspaces
                    ) =>
            {
                crate::overlay::dismiss(self)
            }
            _ => {}
        }
        // A blank tab's load has completed: its new tab page goes in. Once
        // that script has run, the page draws its own background, and white
        // is only what the next document is drawn on. No other script is sent
        // for this: running one counts as a user gesture in whatever page the
        // tab holds by then. A tab that gets no page (not a blank one of the
        // app's: say, its load gave way to another address) has white back
        // at once.
        if let PageEvent::Loading(false) = ev {
            let p = self.proxy.clone();
            let sent = crate::newtab::fill(self, id, move |_| {
                let _ = p.send_event(UserEvent::Page(id, PageEvent::BlankWritten));
            });
            if !sent {
                self.untint(id);
            }
            crate::tab_release::loaded(self, id);
        }
        // A tab that left its blank page has white back by now; if the answer
        // above never came (its renderer died), it gets it here, late.
        if let PageEvent::Url(u) = &ev
            && u != url::BLANK
        {
            self.untint(id);
        }
        let private = self.wins.current().private;
        let Some(tab) = self.wins.current_mut().tabs.get_mut(id) else { return };
        match ev {
            PageEvent::CloseRequested
            | PageEvent::BlankWritten
            | PageEvent::Favicon { .. }
            | PageEvent::Zoom(_)
            | PageEvent::Fullscreen(_)
            | PageEvent::Navigating { .. }
            | PageEvent::Rewrite { .. }
            | PageEvent::Visited { .. }
            | PageEvent::PermissionAsked
            | PageEvent::SleepRefused
            | PageEvent::SleepCheck(_)
            | PageEvent::ReleaseCheck(_) => {}
            PageEvent::Audio { playing, muted } => {
                tab.audible = playing;
                tab.muted = muted;
            }
            PageEvent::NewDocument => tab.title_stale = true,
            PageEvent::Title(t) => {
                tab.title = t.chars().take(512).collect();
                tab.title_stale = false;
                // Not `tab.url`: a typed address shows there before it
                // commits, while the old page may still retitle itself.
                if !private {
                    self.history.retitle(&tab.page_url, &tab.title);
                }
            }
            PageEvent::Url(u) => {
                if u != url::BLANK {
                    tab.new_tab_page = false;
                }
                tab.set_url(crate::url::cap_url(&u));
                tab.page_url.clone_from(&tab.url);
            }
            PageEvent::Loading(l) => {
                tab.loading = l;
                // A page that is in has named itself, and one with the old
                // page's title may not report it again.
                tab.title_stale &= l;
            }
            PageEvent::History { back, forward } => {
                tab.can_back = back;
                tab.can_forward = forward;
            }
        }
        self.win_mut().dirty = true;
    }

    /// Tab `id`'s webview goes back to WebView2's white (see `create_view`).
    fn untint(&mut self, id: TabId) {
        let Some(t) = self.win_mut().tabs.get_mut(id) else { return };
        if !std::mem::take(&mut t.blank_tint) {
            return;
        }
        if let Some(v) = self.view(id) {
            let _ = v.set_background_color(PAGE_BACKGROUND);
        }
    }

    /// Ctrl+T, the strip's "+": a blank tab with the address bar focused, so
    /// fullscreen gives way first (as Chrome shows its toolbar). The new tab,
    /// or None when it could not be made.
    pub fn new_blank_tab(&mut self) -> Option<TabId> {
        self.new_blank_tab_in(None)
    }

    /// `new_blank_tab`, in a container.
    pub fn new_blank_tab_in(&mut self, container: Option<ContainerId>) -> Option<TabId> {
        if self.win().fullscreen.on() {
            page_tools::leave_fullscreen(self);
        }
        let id = self.open_tab_contained(url::BLANK, Placement::End, true, container).ok()?;
        self.focus_address();
        Some(id)
    }

    /// Ctrl+N, the menu's "New window": a window with one new tab, made after
    /// this event (`main`).
    fn new_window(&mut self) {
        if !self.request_window(NewWindow::default()) {
            log!("no new window: {MAX_WINDOWS} are open");
        }
    }

    /// Ctrl+Shift+N, the menu's "New private window": the same, private.
    fn new_private_window(&mut self) {
        if !self.request_window(NewWindow { private: true, ..NewWindow::default() }) {
            log!("no new private window: {MAX_WINDOWS} are open");
        }
    }

    pub fn navigate(&mut self, text: &str) {
        crate::overlay::close(self);
        match resolve_typed(text) {
            Resolved::Empty => {}
            Resolved::Blocked => {
                let _ = self.win().ui.evaluate_script("xb.blocked()");
            }
            Resolved::Settings(section) => crate::settings::open(self, section),
            Resolved::Url(u) => {
                let Some(id) = self.win().tabs.active() else { return };
                if let Some(t) = self.win_mut().tabs.get_mut(id) {
                    t.new_tab_page = u == url::BLANK;
                }
                let u = crate::privacy::before_load(id, &u);
                // Typed in a settings tab: the tab shows that page instead,
                // as in Chrome (its own page is not kept).
                self.leave_settings_page(id, &u);
                if self.view(id).is_none() {
                    // A tab whose webview could not be made: try again, at
                    // the new address.
                    if let Some(t) = self.win_mut().tabs.get_mut(id) {
                        t.set_url(u);
                        t.user_nav_next = true;
                    }
                    self.revive(id);
                    return;
                }
                // Typed into a new tab before its page was in: the address is
                // drawn on white, as any page is.
                if u != url::BLANK {
                    self.untint(id);
                }
                crate::reader::close(self, id);
                // A page that hangs has to end first.
                if self.policy.is_hung(id) {
                    crate::policy::end_and_load(self, id, u);
                } else if self.load_given(id, u.clone()) {
                    crate::policy::leave_page(self, id, u);
                }
            }
        }
    }

    /// Loads `url`, an address the user gave, in tab `id`. Whether it began.
    fn load_given(&mut self, id: TabId, url: String) -> bool {
        let Some(v) = self.view(id) else { return false };
        // WebView2 rejects some URLs outright (E_INVALIDARG); then the
        // tab keeps what it shows and the UI says so.
        if v.load_url(&url).is_err() {
            let _ = self.win().ui.evaluate_script("xb.blocked()");
            return false;
        }
        if self.win().tabs.active() == Some(id) {
            self.focus_view(v);
        }
        if let Some(t) = self.win_mut().tabs.get_mut(id) {
            t.set_url(url);
            t.loading = true;
            t.user_nav_next = true;
        }
        self.win_mut().dirty = true;
        true
    }

    /// `navigate` into a new tab at the end of the strip, in `container`
    /// (`open_tab_contained`): `text` is read, and refused, the same. With
    /// `front` the tab is shown; else it loads behind the active one.
    pub fn navigate_new_tab(&mut self, text: &str, front: bool, container: Option<ContainerId>) {
        crate::overlay::close(self);
        match resolve_typed(text) {
            Resolved::Empty => {}
            Resolved::Blocked => {
                let _ = self.win().ui.evaluate_script("xb.blocked()");
            }
            // Taser's settings are a tab of their own, and are shown.
            Resolved::Settings(section) => crate::settings::open(self, section),
            Resolved::Url(u) => match self.open_tab_contained(&u, Placement::End, front, container) {
                Ok(_) if front => self.focus_after_switch(),
                Ok(_) => {}
                Err(e) => {
                    log!("no new tab: {e}");
                    let _ = self.win().ui.evaluate_script("xb.blocked()");
                }
            },
        }
    }

    /// The strip's home button: the home address in the active tab; with
    /// none set, the new tab page there, the address bar focused (as Ctrl+T).
    pub(crate) fn go_home(&mut self) {
        let home = self.settings.home_url().to_string();
        self.navigate(&home);
        if home == url::BLANK {
            self.focus_address();
        }
    }

    /// Reloads the active tab; one without a webview gets one (loading its
    /// address), as its webview could not be made before.
    fn reload_active(&mut self) {
        if let Some(id) = self.win().tabs.active() {
            self.reload_tab(id);
        }
    }

    /// Loads tab `id`'s page again, or makes the webview it lacks (which takes
    /// the keyboard: for a tab that is not shown, ask only when it has one).
    pub(crate) fn reload_tab(&mut self, id: TabId) {
        crate::reader::close(self, id);
        // A sleeping page is woken first.
        let win = self.win_mut();
        if let Some(tab) = win.tabs.get_mut(id).filter(|t| t.rest == Rest::Asleep)
            && let Some((_, view)) = win.views.iter().find(|(v, _)| *v == id)
        {
            crate::sleep::wake(tab, view);
        }
        let hangs = self.policy.reload_ends_page(id);
        match self.view(id) {
            // `on_process_failed` loads it again once its renderer has gone.
            Some(v) if hangs => native::end_page(v),
            Some(v) => {
                let _ = v.reload();
            }
            None => self.revive(id),
        }
    }

    /// `reload_active`, asking the network again for what the cache holds. A
    /// page that came from a form is sent again, without a question, by this
    /// as by `reload_active`: WebView2 asks one for neither.
    fn reload_active_past_cache(&mut self) {
        let Some(id) = self.win().tabs.active() else { return };
        if self.policy.is_hung(id) {
            return self.reload_tab(id);
        }
        crate::reader::close(self, id);
        match self.view(id) {
            Some(v) => native::devtools(v).call("Page.reload", r#"{"ignoreCache":true}"#, |reply| {
                if reply.is_none() {
                    log!("the page was not reloaded past the cache");
                }
            }),
            None => self.revive(id),
        }
    }

    /// Makes tab `id`'s missing webview (it failed before) and, for the
    /// active tab, shows and focuses it. On failure the tab stays as it was.
    fn revive(&mut self, id: TabId) {
        if let Err(e) = self.create_view(id, true, None) {
            log!("cannot create the webview of tab {id}: {e}");
            self.win_mut().dirty = true;
            return;
        }
        if let Some(t) = self.win_mut().tabs.get_mut(id) {
            t.loading = true;
        }
        let rect = self.content_bounds_of(id);
        if self.on_screen(id)
            && let Some(v) = self.view(id)
        {
            let _ = v.set_bounds(rect);
            native::raise(v);
            let _ = v.set_visible(true);
            // The page went over what hangs over it, as in `reader::present`:
            // the notice (which names who holds the screen), the overlay and
            // an extension's popup.
            if self.win().fullscreen.notice_up() {
                page_tools::raise_notice(self);
            } else {
                crate::overlay::raise(self);
                crate::popup::raise(self);
            }
            if self.win().tabs.active() == Some(id) {
                self.focus_view(v);
            }
        }
        self.win_mut().dirty = true;
    }

    /// Back: out of the reader view if it is up, else back in the page.
    fn go_back(&mut self) {
        match self.win().tabs.active() {
            Some(id) if crate::reader::view(self, id).is_some() => crate::reader::close(self, id),
            _ => self.with_active(|v| v.go_back()),
        }
    }

    /// Forward, in the page: the reader view is left first.
    fn go_forward(&mut self) {
        if let Some(id) = self.win().tabs.active() {
            crate::reader::close(self, id);
        }
        self.with_active(|v| v.go_forward());
    }

    fn with_active(&self, f: impl FnOnce(&WebView) -> wry::Result<()>) {
        if let Some(v) = self.active_view() {
            let _ = f(v);
        }
    }

    pub fn on_theme(&self, theme: Theme) {
        self.win().window.set_background_color(Some(background(theme)));
        let _ = self.win().ui.set_background_color(background(theme));
        if let Some(v) = self.win().overlay.view() {
            let _ = v.set_background_color(crate::overlay::surface(theme));
        }
        // The settings pages are tabs: their webviews have the page's colour.
        for (id, v) in &self.win().views {
            if self.win().tabs.get(*id).is_some_and(|t| !t.is_web()) {
                let _ = v.set_background_color(blank_background(theme));
            }
        }
        for (id, _) in &self.win().readers {
            if let Some(v) = crate::reader::view(self, *id) {
                let _ = v.set_background_color(blank_background(theme));
            }
        }
    }
}

/// The width of the tab column in a window `window_width` wide; 0 while the
/// tabs are along the top. In a narrow window the `saved` width gives way to
/// the page, but never below `SIDE_MIN`. Whole pixels, rounded down: the grip
/// works in whole pixels, and a fraction rounded up there would be sent back
/// as a new width over the saved one.
pub fn side_width(window_width: f64, vertical: bool, collapsed: bool, saved: u16) -> f64 {
    if !vertical {
        return 0.0;
    }
    if collapsed {
        return SIDE_COLLAPSED;
    }
    let chosen = f64::from(saved.clamp(SIDE_MIN, SIDE_MAX));
    chosen.min(window_width - SIDE_PAGE_WIDTH).max(f64::from(SIDE_MIN)).floor()
}

fn side_of(settings: &crate::settings::Settings, window_width: f64) -> f64 {
    side_width(window_width, settings.vertical_tabs, settings.side_collapsed, settings.side_width)
}

/// The tabs whose views are on screen for `active` and the pair drawn with
/// it, the active one first.
fn on_screen(active: Option<TabId>, panes: Option<Split>) -> Vec<TabId> {
    let pair = panes.into_iter().flat_map(|p| [p.left, p.right]);
    active.into_iter().chain(pair.filter(|id| Some(*id) != active)).collect()
}

/// The UI webview: the strip along the top, or, when it `covers` the window
/// (the tab column, two panes), all of it, the pages lying over it.
pub fn ui_rect(size: LogicalSize<f64>, covers: bool, top: TopRows) -> Rect {
    if covers {
        return full_rect(size);
    }
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(size.width, top.height().min(size.height)).into(),
    }
}

/// The page: below the strip, right of the tab column.
pub fn content_rect(size: LogicalSize<f64>, side: f64, top: TopRows) -> Rect {
    let y = top.height();
    Rect {
        position: LogicalPosition::new(side, y).into(),
        size: LogicalSize::new((size.width - side).max(0.0), (size.height - y).max(0.0)).into(),
    }
}

/// The whole window: the page in fullscreen, the strip hidden.
pub fn full_rect(size: LogicalSize<f64>) -> Rect {
    Rect { position: LogicalPosition::new(0.0, 0.0).into(), size: size.into() }
}

/// Height of the message line under the strip (logical px).
pub const MESSAGE_HEIGHT: f64 = 32.0;

/// The UI webview while it shows a message: the strip, and the line over the
/// top of the page (`ui/index.html` puts it under the rows).
pub fn message_rect(size: LogicalSize<f64>, top: TopRows) -> Rect {
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(size.width, (top.height() + MESSAGE_HEIGHT).min(size.height)).into(),
    }
}

/// Width, height and top margin of the fullscreen notice band (logical px).
pub const NOTICE_SIZE: (f64, f64, f64) = (600.0, 40.0, 16.0);

/// The fullscreen notice: a band centred at the top of the window.
pub fn notice_rect(size: LogicalSize<f64>) -> Rect {
    let (w, h, top) = NOTICE_SIZE;
    let w = w.min(size.width);
    Rect {
        position: LogicalPosition::new(((size.width - w) / 2.0).max(0.0), top.min((size.height - h).max(0.0))).into(),
        size: LogicalSize::new(w, h.min(size.height)).into(),
    }
}

/// What the address bar reads `text` as.
fn resolve_typed(text: &str) -> Resolved {
    // An extension's page opens only while it is enabled, and is never
    // searched for (see `ext_ui`).
    match crate::ext_ui::typed_url(text) {
        Some(Some(u)) => Resolved::Url(u),
        Some(None) => Resolved::Blocked,
        None => url::resolve_address_bar(text, &crate::search::current()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_blank_tab_starts_on_the_new_tab_pages_own_background() {
        // The colour a new tab's webview starts on is the one its page then
        // draws (`--page`), light and dark: the tab never changes colour as
        // the page goes in.
        let js = crate::newtab::script("https://duckduckgo.com/?q=", &[], &[], false, &Default::default());
        let page = |(r, g, b, a): (u8, u8, u8, u8)| {
            assert_eq!(a, 0xff, "WebView2 takes no translucent background");
            format!("--page: #{r:02x}{g:02x}{b:02x};")
        };
        let dark = js.find("@media (prefers-color-scheme: dark)").expect("the page has a dark scheme");
        assert!(js[..dark].contains(&page(blank_background(Theme::Light))), "light: {js}");
        assert!(js[dark..].contains(&page(blank_background(Theme::Dark))), "dark: {js}");
    }

    #[test]
    fn the_tab_column_gives_way_to_the_page_in_a_narrow_window() {
        let side = |window, saved| side_width(window, true, false, saved);
        assert_eq!(side(1200.0, SIDE_WIDTH), 220.0);
        assert_eq!(side(1200.0, SIDE_MAX), 400.0);
        // The narrowest window: the page keeps 400, the column takes the rest.
        assert_eq!(side(570.0, SIDE_WIDTH), 170.0);
        assert_eq!(side(700.0, SIDE_MAX), 300.0);
        // Smaller still: the column does not go under its narrowest.
        for window in [559.0, 200.0, 0.0] {
            assert_eq!(side(window, SIDE_MAX), 160.0, "{window}");
        }
        // A fraction (712 physical px at 125%) rounds down, so the grip's
        // right arrow finds no room and the saved width stays.
        assert_eq!(side(569.6, 300), 169.0);
        assert_eq!(side(560.8, 300), 160.0);
        // Whatever the caller saved, the range holds.
        assert_eq!((side(1200.0, 0), side(1200.0, u16::MAX)), (160.0, 400.0));
        assert_eq!(side_width(1200.0, true, true, SIDE_MAX), 48.0);
        assert_eq!(side_width(200.0, true, true, SIDE_WIDTH), 48.0);
        for collapsed in [false, true] {
            assert_eq!(side_width(1200.0, false, collapsed, SIDE_WIDTH), 0.0);
        }
    }

    #[test]
    fn the_page_lies_beside_the_tab_column_and_the_ui_covers_the_window() {
        let parts = |r: Rect| {
            let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
            (p.x, p.y, s.width, s.height)
        };
        let size = LogicalSize::new(1280.0, 800.0);
        // No column: the strip and the page under it.
        assert_eq!(parts(ui_rect(size, false, TopRows::NORMAL)), (0.0, 0.0, 1280.0, 76.0));
        assert_eq!(parts(content_rect(size, 0.0, TopRows::NORMAL)), (0.0, 76.0, 1280.0, 724.0));
        assert_eq!(parts(ui_rect(size, true, TopRows::NORMAL)), (0.0, 0.0, 1280.0, 800.0));
        assert_eq!(parts(content_rect(size, 220.0, TopRows::NORMAL)), (220.0, 76.0, 1060.0, 724.0));
        // A window smaller than the column and the strip leaves no page, not
        // a negative one.
        let parts = parts(content_rect(LogicalSize::new(100.0, 50.0), 160.0, TopRows::NORMAL));
        assert_eq!((parts.2, parts.3), (0.0, 0.0));
    }

    #[test]
    fn a_message_line_adds_to_the_strip_and_stays_in_the_window() {
        let size = |w, h| message_rect(LogicalSize::new(w, h), TopRows::NORMAL).size.to_logical::<f64>(1.0);
        assert_eq!((size(1280.0, 800.0).width, size(1280.0, 800.0).height), (1280.0, 108.0));
        assert_eq!(size(1280.0, 90.0).height, 90.0);
    }

    #[test]
    fn notice_band_is_centred_at_the_top() {
        let r = notice_rect(LogicalSize::new(1920.0, 1080.0));
        let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
        assert_eq!((p.x, p.y, s.width, s.height), (660.0, 16.0, 600.0, 40.0));
        // Never wider than the window.
        let r = notice_rect(LogicalSize::new(480.0, 240.0));
        let (p, s) = (r.position.to_logical::<f64>(1.0), r.size.to_logical::<f64>(1.0));
        assert_eq!((p.x, s.width), (0.0, 480.0));
    }

    #[test]
    fn ui_reload_gives_up_on_third_failure_within_ten_seconds() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut recent = Vec::new();
        assert!(!ui_failed_too_often(&mut recent, t0));
        assert!(!ui_failed_too_often(&mut recent, t0 + s(4)));
        assert!(ui_failed_too_often(&mut recent, t0 + s(9)));
    }

    #[test]
    fn ui_failures_spread_out_keep_reloading() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        let mut recent = Vec::new();
        // One failure every 6 s: never three inside a 10 s window.
        for i in 0..10 {
            assert!(!ui_failed_too_often(&mut recent, t0 + s(6 * i)), "failure {i}");
        }
        // Exactly 10 s apart counts as outside the window.
        let mut recent = Vec::new();
        assert!(!ui_failed_too_often(&mut recent, t0));
        assert!(!ui_failed_too_often(&mut recent, t0 + s(5)));
        assert!(!ui_failed_too_often(&mut recent, t0 + s(10)));
        assert!(ui_failed_too_often(&mut recent, t0 + s(11)));
    }
}
