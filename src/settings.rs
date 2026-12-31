//! Settings (`settings.json`) and their page in the overlay. A small flat
//! file, `{"v":1, ...}`, read back as untrusted (`sanitize`):
//!
//! - `engine`: which search engine the address bar uses for free text
//!   (`duckduckgo`, `google`, `bing` or `custom`).
//! - `custom_engine`: the engine the user added, a `name` and an https `url`
//!   with one `%s` (`search::CustomEngine`); one that does not pass its
//!   checks reads as none, and the choice of it as the default engine.
//! - `startup`: restore the last session, open one blank tab, or open the
//!   home page.
//! - `home`: the address the strip's home button (and a home page start)
//!   opens; empty is the new tab page (`newtab`).
//! - `autofill`: WebView2's general autofill in pages (default on).
//! - `save_passwords`: WebView2 offers to save the passwords typed in pages
//!   (default off). Never in a private window (`Settings::page_offers`).
//! - `download_dir`: where downloads go; empty is WebView2's own folder.
//! - `tracking`: WebView2's tracking prevention level for the content
//!   profile (off, basic, balanced or strict; default balanced, WebView2's
//!   own default).
//! - `https_only`, `strip_params`, `gpc`: HTTPS-only, dropping tracking
//!   parameters from addresses, and Global Privacy Control (`privacy`; all
//!   on by default).
//! - `webrtc`: which of this computer's addresses calls in pages (WebRTC) may
//!   show (standard, hide-local or proxy-only; default standard). Read once,
//!   at start: it is a switch of the browser process (`ui::browser_args`).
//! - `exit_clear`: clear browsing data when Taser quits (default off), and
//!   which kinds: `exit_clear_history`, `exit_clear_cookies`,
//!   `exit_clear_cache` (all on by default; see `exit_clear`).
//! - `appearance`: light or dark for the window, the UI and what sites are
//!   told (system, light or dark; default system, which follows Windows).
//! - `theme`, `theme_color`, `corners`: the colour the interface is tinted
//!   with (`default`, a ready one or `custom`), the own colour as `#rrggbb`,
//!   and square, normal or round corners (`theme`; default `default` and
//!   `normal`).
//! - `language`: the interface language (`system`, `en` or `tr`; default
//!   `system`, which is Turkish when Windows is shown in Turkish and English
//!   otherwise). A change applies at once: `i18n` switches, and the strip and
//!   the settings pages are loaded again to read their text anew.
//! - `updates`: ask GitHub once a day whether a newer Taser exists (`update`;
//!   default on).
//! - `sleep_tabs`: how long a background tab is left unused before its page is
//!   suspended (off, 5m, 30m or 2h; default 30m; `sleep`).
//! - `ctrl_tab_recent`: Ctrl+Tab goes to tabs in the order they were last used
//!   rather than along the strip (default off).
//!
//! The page is a tab of its own, `taser://settings` (`ui/settings.html`, drawn
//! by `ui/js/settings.js`): a UI page in the UI profile, never a content tab.
//! It talks over its own origin-checked IPC channel (`ui::settings_command`),
//! which carries `SettingsCmd` and nothing else. "Clear browsing data" is
//! `overlay::clear_data`, shared with the history list. "Delete all saved
//! passwords" is `delete_passwords`: WebView2 can neither list the passwords it
//! saved nor delete one of them.

use crate::app::{App, SIDE_MAX, SIDE_MIN, SIDE_WIDTH, SideCmd, UserEvent};
use crate::autostart;
use crate::browsers::Browser;
use crate::containers::{self, ContainerCmd};
use crate::default_browser;
use crate::i18n::{self, Language};
use crate::keymap::{self, Keymap};
use crate::newtab_look::{self, NewTabCmd, NewTabSettings};
use crate::page_tools::{DefaultZoom, ZOOM_STEPS, zoom_percent};
use crate::search::{self, CustomEngine, Search};
use crate::shortcut_page::{self, KeyCmd, KeyEdit};
use crate::site_list;
use crate::store::{self, Store, Stored};
use crate::tabs::{Placement, TabId};
use crate::theme::{self, Corners, Look, Rgb, ThemeId};
use crate::toolbar::{Toolbar, ToolbarCmd};
use crate::wallpaper;
use crate::win::Win;
use serde::{Deserialize, Serialize};
use std::path::Path;
#[cfg(any(test, feature = "selftest"))]
use std::sync::atomic::AtomicU16;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

/// Longest download folder path kept or accepted (characters).
pub const MAX_DIR: usize = 1024;

/// Longest home address kept or accepted (characters).
pub const MAX_HOME: usize = 2048;

/// Longest text read as a color (`#rrggbb`).
const MAX_COLOUR: usize = 7;

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    DuckDuckGo,
    Google,
    Bing,
    /// The one the user added (`Settings::custom_engine`).
    Custom,
}

impl Engine {
    pub const ALL: [Engine; 4] = [Engine::DuckDuckGo, Engine::Google, Engine::Bing, Engine::Custom];

    pub fn id(self) -> &'static str {
        match self {
            Engine::DuckDuckGo => "duckduckgo",
            Engine::Google => "google",
            Engine::Bing => "bing",
            Engine::Custom => "custom",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.id() == id)
    }

    /// A built-in engine's search address up to the query; the added one's
    /// is the user's (`Search`).
    pub fn search_url(self) -> Option<&'static str> {
        match self {
            Engine::DuckDuckGo => Some(crate::url::SEARCH_URL),
            Engine::Google => Some("https://www.google.com/search?q="),
            Engine::Bing => Some("https://www.bing.com/search?q="),
            Engine::Custom => None,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Startup {
    /// The tabs of the last session.
    #[default]
    Last,
    /// One blank tab.
    Blank,
    /// One tab with the home page (`Settings::home`).
    Home,
}

impl Startup {
    pub fn id(self) -> &'static str {
        match self {
            Startup::Last => "last",
            Startup::Blank => "blank",
            Startup::Home => "home",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [Startup::Last, Startup::Blank, Startup::Home].into_iter().find(|s| s.id() == id)
    }
}

/// How hard WebView2 blocks trackers. Off leaves blocking to the extensions
/// (uBlock Origin Lite): the way out when the two together break a site.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Tracking {
    /// WebView2 blocks nothing itself.
    Off,
    /// Harmful trackers only.
    Basic,
    /// Also trackers from sites the user has not visited.
    #[default]
    Balanced,
    /// Most trackers everywhere; some sites may break.
    Strict,
}

impl Tracking {
    pub const ALL: [Tracking; 4] = [Tracking::Off, Tracking::Basic, Tracking::Balanced, Tracking::Strict];

    pub fn id(self) -> &'static str {
        match self {
            Tracking::Off => "off",
            Tracking::Basic => "basic",
            Tracking::Balanced => "balanced",
            Tracking::Strict => "strict",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    /// `COREWEBVIEW2_TRACKING_PREVENTION_LEVEL`.
    pub fn level(self) -> i32 {
        match self {
            Tracking::Off => 0,
            Tracking::Basic => 1,
            Tracking::Balanced => 2,
            Tracking::Strict => 3,
        }
    }
}

/// Which of this computer's addresses calls in pages (WebRTC) may show. Fixed
/// when the browser process starts, so a change waits for a restart.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum WebRtc {
    /// Chromium's own behaviour: a page that may use the microphone or camera
    /// sees every address, another one only made-up local names.
    #[default]
    Standard,
    /// Only the address of the default way out: the public one.
    HideLocal,
    /// No direct UDP: calls go through a proxy or a relay, or fail.
    ProxyOnly,
}

impl WebRtc {
    pub const ALL: [WebRtc; 3] = [WebRtc::Standard, WebRtc::HideLocal, WebRtc::ProxyOnly];

    pub fn id(self) -> &'static str {
        match self {
            WebRtc::Standard => "standard",
            WebRtc::HideLocal => "hide-local",
            WebRtc::ProxyOnly => "proxy-only",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|w| w.id() == id)
    }
}

/// Light or dark: Windows' choice, or always one of the two. For the
/// window, the UI (strip and overlay) and what sites are told
/// (`prefers-color-scheme`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// Follows Windows, and changes with it.
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn id(self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// The window's theme (`None` follows Windows).
    pub fn window_theme(self) -> Option<tao::window::Theme> {
        match self {
            Appearance::System => None,
            Appearance::Light => Some(tao::window::Theme::Light),
            Appearance::Dark => Some(tao::window::Theme::Dark),
        }
    }

    /// A WebView2 profile's preferred colour scheme.
    pub fn webview_theme(self) -> wry::Theme {
        match self {
            Appearance::System => wry::Theme::Auto,
            Appearance::Light => wry::Theme::Light,
            Appearance::Dark => wry::Theme::Dark,
        }
    }

    /// The same as WebView2 reports it (`COREWEBVIEW2_PREFERRED_COLOR_SCHEME`).
    pub fn scheme(self) -> i32 {
        match self {
            Appearance::System => 0,
            Appearance::Light => 1,
            Appearance::Dark => 2,
        }
    }
}

/// How high the rows along the top of a window are (`top_rows`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    #[default]
    Normal,
    Compact,
}

impl Density {
    pub const ALL: [Density; 2] = [Density::Normal, Density::Compact];

    pub fn id(self) -> &'static str {
        match self {
            Density::Normal => "normal",
            Density::Compact => "compact",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.id() == id)
    }
}

/// When the bookmarks bar is under the toolbar (`bookmarks::bar`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BookmarksBar {
    #[default]
    Never,
    Always,
    NewTab,
}

impl BookmarksBar {
    pub const ALL: [BookmarksBar; 3] = [BookmarksBar::Never, BookmarksBar::Always, BookmarksBar::NewTab];

    pub fn id(self) -> &'static str {
        match self {
            BookmarksBar::Never => "never",
            BookmarksBar::Always => "always",
            BookmarksBar::NewTab => "newtab",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == id)
    }
}

/// The language of the interface: Windows' own, or always one of ours
/// (`i18n`). Each language is shown under its own name, never translated.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LanguageChoice {
    /// Turkish when Windows is shown in Turkish, English otherwise. Read when
    /// Taser starts and when this setting is picked, not while it runs.
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "tr")]
    Turkish,
}

impl LanguageChoice {
    pub const ALL: [LanguageChoice; 3] = [LanguageChoice::System, LanguageChoice::English, LanguageChoice::Turkish];

    pub fn id(self) -> &'static str {
        match self {
            LanguageChoice::System => "system",
            LanguageChoice::English => "en",
            LanguageChoice::Turkish => "tr",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    /// The language this choice shows when Windows is shown in the language
    /// with id `windows` (`Language::from_windows`).
    pub fn resolve(self, windows: u16) -> Language {
        match self {
            LanguageChoice::System => Language::from_windows(windows),
            LanguageChoice::English => Language::English,
            LanguageChoice::Turkish => Language::Turkish,
        }
    }
}

/// How long a tab is unused before it sleeps (`sleep`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sleep {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "5m")]
    Minutes5,
    /// Long enough that tabs one goes back and forth between stay awake.
    #[default]
    #[serde(rename = "30m")]
    Minutes30,
    #[serde(rename = "2h")]
    Hours2,
}

impl Sleep {
    pub const ALL: [Sleep; 4] = [Sleep::Off, Sleep::Minutes5, Sleep::Minutes30, Sleep::Hours2];

    pub fn id(self) -> &'static str {
        match self {
            Sleep::Off => "off",
            Sleep::Minutes5 => "5m",
            Sleep::Minutes30 => "30m",
            Sleep::Hours2 => "2h",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    /// The unused time after which a tab sleeps; None: never.
    pub fn after(self) -> Option<Duration> {
        let minutes = match self {
            Sleep::Off => return None,
            Sleep::Minutes5 => 5,
            Sleep::Minutes30 => 30,
            Sleep::Hours2 => 120,
        };
        Some(Duration::from_secs(minutes * 60))
    }
}

/// How far back "Clear browsing data" goes. Asked each time, never kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClearRange {
    Hour,
    Day,
    Week,
    /// Four weeks.
    Month,
    All,
}

impl ClearRange {
    pub const ALL: [ClearRange; 5] =
        [ClearRange::Hour, ClearRange::Day, ClearRange::Week, ClearRange::Month, ClearRange::All];

    pub fn id(self) -> &'static str {
        match self {
            ClearRange::Hour => "hour",
            ClearRange::Day => "day",
            ClearRange::Week => "week",
            ClearRange::Month => "month",
            ClearRange::All => "all",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.id() == id)
    }

    /// When the range starts, both in seconds since the epoch; None: no start.
    pub fn start(self, now: u64) -> Option<u64> {
        let hours = match self {
            ClearRange::Hour => 1,
            ClearRange::Day => 24,
            ClearRange::Week => 7 * 24,
            ClearRange::Month => 28 * 24,
            ClearRange::All => return None,
        };
        Some(now.saturating_sub(hours * 3600))
    }
}

/// A part of the settings page, in the order of its sidebar. The page shows
/// one at a time; `taser://settings/<id>` opens it at one, and each settings
/// tab keeps the one it is at (`tabs::TabKind`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Appearance,
    /// "New tab page" (`newtab_look`).
    NewTab,
    Search,
    Startup,
    Tabs,
    /// "Containers" (`containers`).
    Containers,
    Privacy,
    /// "Site permissions" (`site_list`).
    Sites,
    Downloads,
    /// "Keyboard shortcuts" (`shortcut_page`).
    Shortcuts,
    Languages,
    About,
}

impl Section {
    pub const ALL: [Section; 12] = [
        Section::Appearance,
        Section::NewTab,
        Section::Search,
        Section::Startup,
        Section::Tabs,
        Section::Containers,
        Section::Privacy,
        Section::Sites,
        Section::Downloads,
        Section::Shortcuts,
        Section::Languages,
        Section::About,
    ];

    /// The name the address (`taser://settings/privacy`) and the page know it by.
    pub fn id(self) -> &'static str {
        match self {
            Section::Appearance => "appearance",
            Section::NewTab => "newtab",
            Section::Search => "search",
            Section::Startup => "startup",
            Section::Tabs => "tabs",
            Section::Containers => "containers",
            Section::Privacy => "privacy",
            Section::Sites => "sites",
            Section::Downloads => "downloads",
            Section::Shortcuts => "shortcuts",
            Section::Languages => "languages",
            Section::About => "about",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// A value this version does not know reads as the default, and costs
    /// only this field, not the whole file.
    #[serde(deserialize_with = "lenient_default")]
    pub engine: Engine,
    /// The engine the user added, if any.
    #[serde(deserialize_with = "lenient_default")]
    pub custom_engine: Option<CustomEngine>,
    #[serde(deserialize_with = "lenient_default")]
    pub startup: Startup,
    #[serde(deserialize_with = "lenient_on")]
    pub autofill: bool,
    #[serde(deserialize_with = "lenient_off")]
    pub save_passwords: bool,
    #[serde(deserialize_with = "lenient_default")]
    pub download_dir: String,
    #[serde(deserialize_with = "lenient_default")]
    pub tracking: Tracking,
    /// A web address (`home_address`), or empty for the new tab page.
    #[serde(deserialize_with = "lenient_default")]
    pub home: String,
    #[serde(deserialize_with = "lenient_on")]
    pub https_only: bool,
    #[serde(deserialize_with = "lenient_on")]
    pub strip_params: bool,
    #[serde(deserialize_with = "lenient_on")]
    pub gpc: bool,
    #[serde(deserialize_with = "lenient_default")]
    pub webrtc: WebRtc,
    #[serde(deserialize_with = "lenient_off")]
    pub exit_clear: bool,
    #[serde(deserialize_with = "lenient_on")]
    pub exit_clear_history: bool,
    #[serde(deserialize_with = "lenient_on")]
    pub exit_clear_cookies: bool,
    #[serde(deserialize_with = "lenient_on")]
    pub exit_clear_cache: bool,
    #[serde(deserialize_with = "lenient_default")]
    pub appearance: Appearance,
    /// The colour the interface is tinted with (`theme`).
    #[serde(deserialize_with = "lenient_default")]
    pub theme: ThemeId,
    /// The own colour, kept while a ready theme is chosen.
    #[serde(deserialize_with = "lenient_default")]
    pub theme_color: Rgb,
    #[serde(deserialize_with = "lenient_default")]
    pub corners: Corners,
    #[serde(deserialize_with = "lenient_default")]
    pub density: Density,
    #[serde(deserialize_with = "lenient_default")]
    pub bookmarks_bar: BookmarksBar,
    #[serde(deserialize_with = "lenient_default")]
    pub language: LanguageChoice,
    /// The daily check for a new version (`update`).
    #[serde(rename = "updates", deserialize_with = "lenient_on")]
    pub update_check: bool,
    /// Whether the first start installs uBlock Origin Lite (read by
    /// `src/firstrun.rs`).
    /// Setup writes it from its privacy page; a file without it (no Setup,
    /// or one from before Setup asked) reads as on. No settings page
    /// switch: the extension is removed from the Extensions page.
    #[serde(deserialize_with = "lenient_on")]
    pub first_run_ublock: bool,
    #[serde(deserialize_with = "lenient_default")]
    pub sleep_tabs: Sleep,
    #[serde(deserialize_with = "lenient_off")]
    pub ctrl_tab_recent: bool,
    /// Ask before a close that loses several tabs (`close_ask`).
    #[serde(deserialize_with = "lenient_on")]
    pub confirm_close: bool,
    /// Every download asks where to save it (`downloads::ask`).
    #[serde(deserialize_with = "lenient_off")]
    pub ask_download: bool,
    /// The zoom of a page that has none of its own (`page_tools`).
    #[serde(deserialize_with = "lenient_default")]
    pub default_zoom: DefaultZoom,
    /// The tabs in a column down the left of the window (`app::side_width`).
    #[serde(deserialize_with = "lenient_off")]
    pub vertical_tabs: bool,
    /// That column's width as it was last chosen, in logical px.
    #[serde(deserialize_with = "lenient_side_width")]
    pub side_width: u16,
    /// The column folded to its icons.
    #[serde(deserialize_with = "lenient_off")]
    pub side_collapsed: bool,
    /// What is still to be brought from another browser (`import`). Setup
    /// writes it; Taser takes each part off once it is done.
    #[serde(deserialize_with = "lenient_default")]
    pub import: Import,
    /// The user's own keyboard shortcuts, over the defaults (`keymap`).
    #[serde(skip_serializing_if = "Keymap::is_default")]
    pub shortcuts: Keymap,
    /// How the new tab page looks and the user's shortcuts on it
    /// (`newtab_look`).
    #[serde(deserialize_with = "lenient_default")]
    pub newtab: NewTabSettings,
    /// The toolbar's optional buttons (`toolbar`), lenient by itself.
    pub toolbar: Toolbar,
}

/// The `import` object of settings.json: asked for on Setup's import page,
/// worked off by `src/import.rs`. The default asks for nothing.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Import {
    #[serde(deserialize_with = "lenient_default")]
    pub from: Option<Browser>,
    #[serde(deserialize_with = "lenient_off")]
    pub bookmarks: bool,
    #[serde(deserialize_with = "lenient_off")]
    pub history: bool,
    #[serde(deserialize_with = "lenient_off")]
    pub extensions: bool,
    /// Starts that have worked on it, counted before the work, so one that
    /// never ends is given up.
    #[serde(deserialize_with = "lenient_default")]
    pub tries: u8,
    /// The extensions still to be installed, kept from the first read of the
    /// other browser's list: a later start installs from this and never reads
    /// the list again, so what was removed since does not come back. None
    /// until the list has been read.
    #[serde(deserialize_with = "lenient_pending", skip_serializing_if = "Option::is_none")]
    pub pending: Option<Vec<PendingExtension>>,
}

/// Extensions kept in `Import::pending`, at most (Taser installs no more from
/// another browser).
pub const MAX_PENDING: usize = 100;
/// Characters of a pending extension's name that are kept (`PAGE_NAMES` in
/// `import` shows no more).
const MAX_PENDING_NAME: usize = 60;

/// One extension of `Import::pending`: its id, checked, and a name fit to show.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct PendingExtension {
    id: String,
    name: String,
}

impl PendingExtension {
    /// None unless `id` has the form of an extension id. The name is cleaned
    /// and cut; the id stands for an empty one.
    pub fn new(id: &str, name: &str) -> Option<Self> {
        if !crate::crx::is_extension_id(id) {
            return None;
        }
        let name: String = crate::webstore::clean_name(name).chars().take(MAX_PENDING_NAME).collect();
        let name = if name.is_empty() { id.to_owned() } else { name };
        Some(Self { id: id.to_owned(), name })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A list that is there but is not sound keeps its good entries, or none: it
/// stays a list, so the other browser is never read again because of it.
fn lenient_pending<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<PendingExtension>>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let items = v.as_array().map(Vec::as_slice).unwrap_or_default();
    let text =
        |item: &serde_json::Value, key: &str| item.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
    Ok(Some(
        items
            .iter()
            .filter_map(|item| PendingExtension::new(&text(item, "id")?, &text(item, "name").unwrap_or_default()))
            .take(MAX_PENDING)
            .collect(),
    ))
}

pub(crate) fn lenient_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

/// Anything but a boolean reads as on (the default of every switch here).
pub(crate) fn lenient_on<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_bool().unwrap_or(true))
}

/// Anything but a boolean reads as off (for a switch that defaults off).
pub(crate) fn lenient_off<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_bool().unwrap_or(false))
}

/// Anything but a whole number reads as the default width; one too big for
/// the field reads as the biggest (`sanitize` clamps the range).
fn lenient_side_width<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let width = serde_json::Value::deserialize(d)?.as_u64();
    Ok(width.map_or(SIDE_WIDTH, |w| u16::try_from(w).unwrap_or(u16::MAX)))
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            engine: Engine::default(),
            custom_engine: None,
            startup: Startup::default(),
            autofill: true,
            save_passwords: false,
            download_dir: String::new(),
            tracking: Tracking::default(),
            home: String::new(),
            https_only: true,
            strip_params: true,
            gpc: true,
            webrtc: WebRtc::default(),
            exit_clear: false,
            exit_clear_history: true,
            exit_clear_cookies: true,
            exit_clear_cache: true,
            appearance: Appearance::default(),
            theme: ThemeId::default(),
            theme_color: Rgb::default(),
            corners: Corners::default(),
            density: Density::default(),
            bookmarks_bar: BookmarksBar::default(),
            language: LanguageChoice::default(),
            update_check: true,
            first_run_ublock: true,
            sleep_tabs: Sleep::default(),
            ctrl_tab_recent: false,
            default_zoom: DefaultZoom::default(),
            confirm_close: true,
            ask_download: false,
            vertical_tabs: false,
            side_width: SIDE_WIDTH,
            side_collapsed: false,
            import: Import::default(),
            shortcuts: Keymap::default(),
            newtab: NewTabSettings::default(),
            toolbar: Toolbar::default(),
        }
    }
}

impl Settings {
    /// What WebView2 may do in the pages of a window, private or not: fill in
    /// forms, and offer to save passwords. A private window's never do either.
    pub fn page_offers(&self, private: bool) -> (bool, bool) {
        (self.autofill && !private, self.save_passwords && !private)
    }

    /// The theme colour and corners, as `theme` draws them. A theme that
    /// follows a kept picture has its colour in `State::look` only.
    pub fn look(&self) -> Look {
        let background = (self.theme == ThemeId::Background).then(|| self.newtab.seed()).flatten();
        Look { theme: self.theme, own: self.theme_color, background, corners: self.corners }
    }
}

/// The web address `text` names, as the address bar would go to it, or
/// `None` when the address bar would search for it, refuse it, or go
/// somewhere that is not a web page.
pub fn home_address(text: &str) -> Option<String> {
    let text = crate::url::cleaned(text.trim());
    if text.is_empty() || text.chars().count() > MAX_HOME {
        return None;
    }
    let search = search::current();
    match crate::url::resolve_with(&text, &search) {
        crate::url::Resolved::Url(u)
            if (u.starts_with("https://") || u.starts_with("http://"))
                && u.chars().count() <= MAX_HOME
                && u != search.url(&text)
                && search.keyword(&text).is_none() =>
        {
            Some(u)
        }
        _ => None,
    }
}

/// What a home setting read back may be: empty, or an address as
/// `home_address` gives it.
fn valid_home(home: &str) -> bool {
    home.is_empty() || home_address(home).as_deref() == Some(home)
}

/// A download folder as it is kept and handed to WebView2: `/` written as
/// `\`. Windows takes either in a path, but `SetDefaultDownloadFolderPath`
/// accepts `C:/x` and then every download fails. Call it before `valid_dir`.
/// The length stays the same, and a leading `//` becomes `\\`, which
/// `valid_dir` still refuses as UNC.
fn normalize_dir(dir: &str) -> String {
    dir.replace('/', "\\")
}

/// A download folder worth passing to WebView2: absolute, plain text, written
/// with `\` only (see `normalize_dir`), and not a folder whose files Windows
/// runs at sign-in.
fn valid_dir(dir: &str) -> bool {
    // No UNC or device paths: `is_dir()` on an unreachable host stalls the
    // thread that looks and sends NTLM credentials.
    !dir.is_empty()
        && dir.chars().count() <= MAX_DIR
        && !dir.contains('/')
        && !dir.chars().any(char::is_control)
        && !dir.starts_with(['/', '\\'])
        && Path::new(dir).is_absolute()
        && !startup_folders().iter().any(|s| inside(dir, s))
}

/// `dir` is `root` or a folder below it, compared the way Windows compares
/// paths: case aside, either separator, trailing separators and `.`/`..`
/// steps resolved by text. (A short 8.3 name or a junction still gets past;
/// this is a guard against a slip, not a sandbox.)
fn inside(dir: &str, root: &str) -> bool {
    fn steps(p: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for part in p.split(['\\', '/']).filter(|s| !s.is_empty() && *s != ".") {
            if part == ".." {
                if out.len() > 1 {
                    out.pop();
                }
            } else {
                // Windows drops trailing dots and spaces: `Startup.` is Startup.
                let part = part.trim_end_matches(['.', ' ']);
                if !part.is_empty() {
                    out.push(part.to_lowercase());
                }
            }
        }
        out
    }
    let (dir, root) = (steps(dir), steps(root));
    !root.is_empty() && dir.starts_with(&root)
}

/// The per-user and all-users Startup folders, asked of Windows once.
fn startup_folders() -> &'static [String] {
    static FOLDERS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FOLDERS.get_or_init(|| {
        #[cfg(windows)]
        {
            use windows::Win32::UI::Shell::{FOLDERID_CommonStartup, FOLDERID_Startup};
            [FOLDERID_Startup, FOLDERID_CommonStartup].iter().filter_map(known_folder).collect()
        }
        #[cfg(not(windows))]
        Vec::new()
    })
}

/// Where Windows says known folder `id` is, whether or not anything is there:
/// checking would look at the disk, which a dead drive holds up, and this is
/// asked on the UI thread.
#[cfg(windows)]
fn known_folder(id: &windows::core::GUID) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};
    // SAFETY: `id` is a live GUID. On success `p` is a NUL-terminated string
    // the shell allocated: it is read, then freed once with the COM
    // allocator, and not used after.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// The OS Downloads folder (not WebView2's profile value, which keeps whatever
/// was chosen last).
#[cfg(windows)]
fn os_downloads() -> Option<String> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads).filter(|d| valid_dir(d))
}

/// Elsewhere there is no known-folder API; WebView2's own default stands.
#[cfg(not(windows))]
fn os_downloads() -> Option<String> {
    None
}

impl Stored for Settings {
    const NAME: &'static str = "settings.json";
    // Room for every field at its longest at once: a file over this is
    // neither written nor read.
    const MAX_BYTES: u64 = 128 * 1024;

    fn sanitize(&mut self) {
        // A profile written with `C:/x` reads as `C:\x` and is saved so.
        self.download_dir = normalize_dir(&self.download_dir);
        if !valid_dir(&self.download_dir) {
            self.download_dir.clear();
        }
        if !valid_home(&self.home) {
            self.home.clear();
        }
        if self.engine == Engine::Custom && self.custom_engine.is_none() {
            self.engine = Engine::default();
        }
        self.side_width = self.side_width.clamp(SIDE_MIN, SIDE_MAX);
    }
}

/// The appearance new webviews are made with (`ui`, `App::open_tab`), so a
/// page never paints first in the other scheme.
static APPEARANCE: AtomicU8 = AtomicU8::new(0);

pub fn appearance() -> Appearance {
    Appearance::ALL.get(usize::from(APPEARANCE.load(Ordering::Relaxed))).copied().unwrap_or_default()
}

fn set_appearance(a: Appearance) {
    let i = Appearance::ALL.iter().position(|&x| x == a).unwrap_or(0);
    APPEARANCE.store(i as u8, Ordering::Relaxed);
}

/// What `GetUserDefaultUILanguage` would say, for a self-test build and a
/// unit test: the runner's own language must not change a result, so Windows
/// is English there unless a step says otherwise.
#[cfg(any(test, feature = "selftest"))]
pub static WINDOWS_LANGUAGE: AtomicU16 = AtomicU16::new(0x0409);

/// The id of the language Windows is shown in.
fn windows_language() -> u16 {
    #[cfg(any(test, feature = "selftest"))]
    {
        WINDOWS_LANGUAGE.load(Ordering::Relaxed)
    }
    #[cfg(not(any(test, feature = "selftest")))]
    {
        crate::native::ui_language()
    }
}

/// Makes the language `choice` stands for the one in use (`i18n`). True if
/// that is another language than the one in use before.
fn set_language(choice: LanguageChoice) -> bool {
    let lang = choice.resolve(windows_language());
    let changed = i18n::current() != lang;
    i18n::set_current(lang);
    changed
}

/// The theme the UI's webviews are built with: none for the default
/// (WebView2 follows Windows unless told otherwise), the choice otherwise,
/// so the strip's first paint is already in it.
pub fn ui_build_theme() -> Option<wry::Theme> {
    let a = appearance();
    (a != Appearance::System).then(|| a.webview_theme())
}

/// Gives `view`'s profile the current appearance, unless it has it already.
/// Setting it is profile-wide and reaches every page open in the profile,
/// so a value it already has is never written again: on a fresh profile
/// with the default nothing is written at all.
pub fn give_appearance(view: &wry::WebView) -> bool {
    let a = appearance();
    crate::native::color_scheme(view) == Some(a.scheme()) || set_view_theme(view, a)
}

fn set_privacy(s: &Settings) {
    crate::privacy::set(s.https_only, s.strip_params, s.gpc);
}

impl Settings {
    /// The engines the address bar searches with.
    fn search(&self) -> Search {
        Search { engine: self.engine, custom: self.custom_engine.clone() }
    }
}

/// Makes the settings' engines the ones searched with, the new tab pages'
/// search box included.
fn apply_search(app: &mut App) {
    search::set(app.settings.value.search());
    crate::newtab::refresh(app);
}

/// What `App` keeps: the values, and where they are saved.
#[derive(Default)]
pub struct State {
    pub value: Settings,
    store: Option<Store<Settings>>,
    /// The OS Downloads folder, what an empty setting goes back to.
    system_dir: Option<String>,
    /// The download folder is still to be set: there was no tab to set it
    /// through yet (see `on_view_created`).
    folder_pending: bool,
    /// The number of the last look at a folder (`next_look`).
    folder_looks: u64,
    /// The newest answer taken about the chosen download folder.
    folder_seen: Option<Looked>,
    /// The folder in use that is being looked for, until the disk answers
    /// (`refresh_folder`).
    folder_looking: Option<String>,
    /// The folder a settings tab asked for, until the disk says whether it is
    /// there (`on_folder_looked`).
    folder_choice: Option<Choice>,
    /// The number of the look under way for such a request. One at a time, so
    /// that pressing "Apply" again on a drive that hangs collects no threads.
    folder_asking: Option<u64>,
    /// The same for the tracking prevention level.
    tracking_pending: bool,
    /// What a quit that is not clean leaves to clear (`exit_clear`).
    pub exit_marker: crate::exit_clear::Marker,
    /// The settings tab whose language pick is being loaded again: when its
    /// page says it is ready (`SettingsCmd::Ready`), it says "language-ok".
    language_notice: Option<TabId>,
    /// The settings tab that asked to clear browsing data: it is told how it
    /// went (`on_cleared`).
    clear_tab: Option<TabId>,
    /// Hidden pages that "Clear browsing data" went through for profiles with
    /// no page open; dropped when the answer comes.
    pub scratch: Vec<wry::WebView>,
    /// The clear behind "Delete all saved passwords", while it is under way.
    password_delete: Option<PasswordDelete>,
    /// The sites with saved permissions, as last read.
    pub sites: site_list::SiteList,
    /// A change of keyboard shortcuts under way.
    pub key_edit: KeyEdit,
    /// The new tab page's picture.
    pub new_tab: newtab_look::State,
}

/// A deletion of every saved password whose answer is awaited.
struct PasswordDelete {
    /// The settings tab that is told how it went.
    tab: TabId,
    /// The hidden pages it goes through, as `State::scratch`. Held of its own:
    /// a "Clear browsing data" meanwhile must not drop them.
    _scratch: Vec<wry::WebView>,
}

/// What look number `look` found at `dir`.
struct Looked {
    look: u64,
    dir: String,
    there: bool,
}

/// The folder settings tab `tab` asked for, and the number of the look that
/// was started for it: none while it waits for an earlier request's look.
struct Choice {
    look: Option<u64>,
    dir: String,
    tab: TabId,
}

impl State {
    /// A settings tab asked to clear browsing data and has not been told yet.
    #[cfg(feature = "selftest")]
    pub fn asking_to_clear(&self) -> bool {
        self.clear_tab.is_some()
    }

    /// A settings tab asked for a download folder and the disk has not said
    /// yet whether it is there.
    #[cfg(feature = "selftest")]
    pub fn asking_for_folder(&self) -> bool {
        self.folder_choice.is_some()
    }

    /// The number of a new look at a folder: a later one has a larger one.
    fn next_look(&mut self) -> u64 {
        self.folder_looks += 1;
        self.folder_looks
    }

    /// The folder of the request that still needs its look: none while the
    /// look for an earlier request is under way.
    fn next_request(&self) -> Option<&str> {
        if self.folder_asking.is_some() {
            return None;
        }
        self.folder_choice.as_ref().filter(|c| c.look.is_none()).map(|c| c.dir.as_str())
    }

    /// Look number `look` was started for the waiting request.
    fn request_looked_for(&mut self, look: u64) {
        self.folder_asking = Some(look);
        if let Some(choice) = &mut self.folder_choice {
            choice.look = Some(look);
        }
    }

    /// The chosen download folder, if the newest answer about it found it.
    fn found_folder(&self) -> Option<&str> {
        self.folder_seen.as_ref().filter(|seen| seen.there).map(|seen| seen.dir.as_str())
    }

    /// What the folder box of settings tab `tab` shows: the folder it asked
    /// for while the disk has not answered, else the saved one.
    fn shown_folder(&self, tab: TabId) -> &str {
        self.folder_choice.as_ref().filter(|c| c.tab == tab).map_or(&self.value.download_dir, |c| &c.dir)
    }

    /// Takes in what look number `look` found at `dir`. Returns the tab that
    /// asked for `dir`, if one is waiting, and whether the webviews are to be
    /// given the download folder again. A folder a tab asked for becomes the
    /// setting if it is there; any other answer counts only while `dir` is the
    /// setting.
    ///
    /// Answers come in any order, as a drive can hold one up for long: one
    /// older than what was already taken about `dir` is dropped. A request
    /// whose look is under way is answered by it, or by a later one at the same
    /// folder that got there first; never by an earlier one.
    fn folder_looked(&mut self, look: u64, dir: String, there: bool) -> (Option<TabId>, bool) {
        if self.folder_looking.as_ref() == Some(&dir) {
            self.folder_looking = None;
        }
        if self.folder_asking == Some(look) {
            self.folder_asking = None;
        }
        if self.folder_seen.as_ref().is_some_and(|seen| seen.dir == dir && seen.look > look) {
            return (None, false);
        }
        let answered = |c: &mut Choice| c.dir == dir && c.look.is_some_and(|own| own <= look);
        let asked = self.folder_choice.take_if(answered).map(|c| c.tab);
        if asked.is_some() && there {
            self.value.download_dir.clone_from(&dir);
            self.save();
        }
        let mut changed = false;
        if self.value.download_dir == dir {
            changed = self.found_folder() != there.then_some(dir.as_str());
            self.folder_seen = Some(Looked { look, dir, there });
        }
        (asked, changed || asked.is_some())
    }

    /// Reads `settings.json` from `dir` (none: defaults, nothing saved).
    pub fn open(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else { return Self::default() };
        let mut store = Store::<Settings>::new(dir);
        let loaded = store.load();
        if loaded.source == store::Source::Backup {
            log!("{} restored from its backup", Settings::NAME);
        }
        search::set(loaded.value.search());
        set_appearance(loaded.value.appearance);
        theme::set(loaded.value.look());
        set_language(loaded.value.language);
        set_privacy(&loaded.value);
        keymap::publish(&loaded.value.shortcuts);
        Self {
            value: loaded.value,
            store: Some(store),
            system_dir: None,
            folder_pending: false,
            folder_looks: 0,
            folder_seen: None,
            folder_looking: None,
            folder_choice: None,
            folder_asking: None,
            tracking_pending: false,
            exit_marker: crate::exit_clear::Marker::open(Some(dir)),
            language_notice: None,
            clear_tab: None,
            scratch: Vec::new(),
            password_delete: None,
            sites: site_list::SiteList::default(),
            key_edit: KeyEdit::default(),
            new_tab: newtab_look::State::default(),
        }
    }

    pub(crate) fn save(&mut self) {
        if let Some(s) = &mut self.store {
            s.save(&self.value);
        }
    }

    /// Puts `map` in use and keeps it. False when it already was.
    pub fn set_shortcuts(&mut self, map: Keymap) -> bool {
        if self.value.shortcuts == map {
            return false;
        }
        keymap::publish(&map);
        self.value.shortcuts = map;
        self.save();
        true
    }

    /// Records how far the import has got. While the last write failed it is
    /// written even if unchanged: a later start must not act on the file's
    /// older answer (install again what was removed, bring back history that
    /// was cleared).
    pub fn set_import(&mut self, import: Import) {
        let behind = self.store.as_ref().is_some_and(Store::behind);
        if self.value.import != import || behind {
            self.value.import = import;
            self.save();
        }
    }

    /// `set_import`, then `done` with whether settings.json holds it, on
    /// another thread (`Store::save_then`): nothing is installed or read that
    /// a later start would not know of.
    pub fn set_import_then(&mut self, import: Import, done: impl FnOnce(bool) + Send + 'static) {
        self.value.import = import;
        match &mut self.store {
            Some(store) => store.save_then(&self.value, done),
            None => done(false),
        }
    }

    /// Where the home button goes: the home address, or the new tab page.
    pub fn home_url(&self) -> &str {
        if self.value.home.is_empty() { crate::url::BLANK } else { &self.value.home }
    }

    /// The first tab's address when no session is brought back.
    pub fn start_url(&self) -> &str {
        if self.value.startup == Startup::Home { self.home_url() } else { crate::url::BLANK }
    }
}

/// Puts the settings to work: the download folder, tracking prevention and
/// autofill and password saving, on every webview there is (new tabs get the
/// last two when they are made; the other two belong to the shared profile).
pub fn apply(app: &mut App) {
    apply_folder(app);
    apply_tracking(app);
    apply_page_offers(app);
    crate::native::set_ask_download(app.settings.value.ask_download);
}

/// The level belongs to the content tabs' profile (where the extensions
/// are too), never the UI's own, so it is set through a tab, like the
/// download folder. WebView2 keeps the level in the profile as well; this
/// file stays the source. False if WebView2 refused (a runtime without
/// `ICoreWebView2Profile3`); with no tab yet it waits and counts as done.
fn apply_tracking(app: &mut App) -> bool {
    let level = app.settings.value.tracking.level();
    // The private profile and each container's have their own level; they
    // follow the setting too.
    for v in app.private_view().into_iter().chain(app.container_views().map(|(_, v)| v)) {
        crate::native::set_tracking(v, level);
    }
    let Some(v) = app.content_view() else {
        app.settings.tracking_pending = true;
        return true;
    };
    let ok = crate::native::set_tracking(v, level);
    app.settings.tracking_pending = false;
    if !ok {
        log!("tracking prevention level not set");
    }
    ok
}

/// Every window, the UI's profile (strip and overlay) and the content tabs'
/// profile (the tabs, their extensions and popups) take the appearance at
/// once; webviews made later are made with it (`appearance`). Changing it
/// only repaints: nothing reloads. False if WebView2 refused it.
pub(crate) fn apply_appearance(app: &mut App) -> bool {
    let a = app.settings.value.appearance;
    set_appearance(a);
    let mut ok = true;
    app.each_window(|app| {
        app.win().window.set_theme(a.window_theme());
        // The window's own event says so too, but not when the theme it
        // reports stays the same (Dark while Windows is dark, say).
        app.on_theme(app.win().window.theme());
        ok &= give_appearance(&app.win().ui);
        // The reader views share a profile of their own.
        for (id, _) in &app.win().readers {
            if let Some(v) = crate::reader::view(app, *id) {
                ok &= give_appearance(v);
            }
        }
    });
    // With no tab open, the next tab gives it.
    if let Some(v) = app.content_view() {
        ok &= give_appearance(v);
    }
    for v in app.private_view().into_iter().chain(app.container_views().map(|(_, v)| v)) {
        ok &= give_appearance(v);
    }
    if !ok {
        log!("appearance not set");
    }
    ok
}

/// Takes the theme colour and the corners to every window at once: the native
/// backgrounds, the pages of `xb://ui` that are up (a page loaded from now on
/// gets them as `theme.css`) and the blank new tabs. Nothing reloads; an error
/// page already shown keeps its colours until it is loaded again.
pub(crate) fn apply_look(app: &mut App) {
    let look = app.settings.value.look();
    theme::set(look);
    let js = look.restyle_script();
    app.each_window(|app| {
        app.on_theme(app.win().window.theme());
        let win = app.win();
        let settings_pages =
            win.views.iter().filter(|(id, _)| win.tabs.get(*id).is_some_and(|t| !t.is_web())).map(|(_, v)| v);
        let readers = win.readers.iter().filter_map(|(id, _)| crate::reader::view(app, *id));
        for view in std::iter::once(&win.ui).chain(win.overlay.view()).chain(settings_pages).chain(readers) {
            if let Err(e) = view.evaluate_script(&js) {
                log!("the theme was not applied to a view: {e}");
            }
        }
    });
    crate::newtab::refresh(app);
}

/// Sets the preferred colour scheme of `view`'s profile.
fn set_view_theme(view: &wry::WebView, a: Appearance) -> bool {
    #[cfg(windows)]
    {
        use wry::WebViewExtWindows;
        view.set_theme(a.webview_theme()).is_ok()
    }
    #[cfg(not(windows))]
    {
        let _ = (view, a);
        true
    }
}

fn apply_page_offers(app: &App) {
    for (_, w) in app.wins.iter() {
        let (autofill, passwords) = app.settings.value.page_offers(w.private);
        for (_, v) in w.page_views() {
            // A private window's pages never offer to fill in or save anything.
            if let Err(e) = crate::native::apply_content_settings(v, autofill, passwords) {
                // A private view was made with it off (`App::create_view`), so a
                // failure here leaves it as it was.
                log!("the autofill and password settings were not applied to a view: {e:?}");
            }
        }
    }
}

/// The privacy switches, for every tab's next navigation; GPC's header and
/// script into or out of every tab (new tabs get them when made).
fn apply_privacy(app: &mut App) {
    set_privacy(&app.settings.value);
    let gpc = app.settings.value.gpc;
    for (_, w) in app.wins.iter_mut() {
        for (id, v) in &w.views {
            let Some(tab) = w.tabs.get_mut(*id).filter(|t| t.is_web()) else { continue };
            // The script is registered with the page's renderer, which a
            // sleeping page has stopped. A switch that leaves GPC as it was
            // wakes nothing.
            if crate::native::gpc_on(*id) != gpc {
                crate::sleep::wake(tab, v);
            }
            let _ = crate::native::apply_gpc(v, *id, gpc);
        }
    }
}

/// Puts the download folder to work without holding the UI thread up for the
/// disk: what is known is set at once, and the chosen folder is looked for in
/// the background (`on_folder_looked`).
fn apply_folder(app: &mut App) {
    set_folder(app);
    refresh_folder(app);
}

/// The download folder belongs to the content tabs' profile (the UI has its
/// own, `ui::UI_PROFILE`), so it is set through a tab; any tab will do. With
/// none yet (the restored tab's webview could not be made), the first one
/// made later does it (`on_view_created`).
fn set_folder(app: &mut App) {
    let Some(dir) = folder_to_use(&mut app.settings) else { return };
    for v in app.private_view().into_iter().chain(app.container_views().map(|(_, v)| v)) {
        crate::native::set_download_folder(v, &dir);
    }
    match app.content_view() {
        Some(v) => {
            crate::native::set_download_folder(v, &dir);
            app.settings.folder_pending = false;
        }
        None => app.settings.folder_pending = true,
    }
}

/// Looks again for the chosen folder, unless a look for it is still waiting
/// for the disk (so a slow drive does not collect threads).
fn refresh_folder(app: &mut App) {
    let Some(dir) = download_dirs(&mut app.settings).chosen else { return };
    if app.settings.folder_looking.as_ref() != Some(&dir) && look_for_folder(app, dir.clone()).is_some() {
        app.settings.folder_looking = Some(dir);
    }
}

/// Looks on a thread of its own whether `dir`, which `valid_dir` passed, is a
/// folder, and says so with `UserEvent::FolderLooked`. A sleeping or
/// disconnected drive can hold the answer up for a long time; the thread does
/// nothing else and ends with it. Returns the look's number, or None if the
/// thread could not be started.
fn look_for_folder(app: &mut App, dir: String) -> Option<u64> {
    let look = app.settings.next_look();
    let proxy = app.proxy().clone();
    std::thread::Builder::new()
        .name("xb-folder".into())
        .spawn(move || {
            let there = Path::new(&dir).is_dir();
            let _ = proxy.send_event(UserEvent::FolderLooked { look, dir, there });
        })
        .map_err(|e| log!("cannot look for the download folder: {e}"))
        .ok()
        .map(|_| look)
}

/// A look `look_for_folder` started has answered. The tab that asked for the
/// folder, if one did, is told how it went.
pub fn on_folder_looked(app: &mut App, look: u64, dir: String, there: bool) {
    let (asked, set) = app.settings.folder_looked(look, dir, there);
    if set {
        set_folder(app);
    }
    if let Some(tab) = asked {
        render_all(app, tab, if there { "folder-ok" } else { "folder-bad" });
    }
    // The look that ended may have kept a later request waiting.
    if let Some(tab) = app.settings.folder_choice.as_ref().map(|c| c.tab)
        && !look_for_request(app)
    {
        render_all(app, tab, "folder-bad");
    }
}

/// Starts the look the waiting request needs, unless an earlier request's is
/// still under way. False: no thread could be started, and the request is
/// dropped.
fn look_for_request(app: &mut App) -> bool {
    let Some(dir) = app.settings.next_request().map(str::to_owned) else { return true };
    let Some(look) = look_for_folder(app, dir) else {
        app.settings.folder_choice = None;
        return false;
    };
    app.settings.request_looked_for(look);
    true
}

/// The folders downloads may go to: the chosen one, if any is, and Windows'.
pub struct DownloadDirs {
    chosen: Option<String>,
    system: Option<String>,
}

impl DownloadDirs {
    /// The chosen folder if it is there, else Windows'. This looks at the disk,
    /// which a sleeping drive or a disconnected mapped one can hold up: never
    /// on the UI thread.
    pub fn pick(self) -> Option<String> {
        self.chosen.filter(|d| Path::new(d).is_dir()).or(self.system)
    }
}

fn download_dirs(s: &mut State) -> DownloadDirs {
    if s.system_dir.is_none() {
        s.system_dir = os_downloads();
    }
    let chosen = Some(s.value.download_dir.as_str()).filter(|d| valid_dir(d));
    DownloadDirs { chosen: chosen.map(str::to_owned), system: s.system_dir.clone() }
}

/// The folder downloads go to, as far as is known without looking at the disk:
/// the chosen one if the last look found it, else Windows'.
fn folder_to_use(s: &mut State) -> Option<String> {
    let DownloadDirs { chosen, system } = download_dirs(s);
    chosen.filter(|d| s.found_folder() == Some(d.as_str())).or(system)
}

/// The folders downloads may go to now: a screenshot is saved there too.
pub fn download_dir_in_effect(app: &mut App) -> DownloadDirs {
    download_dirs(&mut app.settings)
}

/// A webview was made in a profile of its own (`XbPrivate`, or a
/// container's) that the other settings did not reach: gives it the tracking
/// level and the download folder before its first page loads (the appearance
/// follows as for any tab). Downloads are kept there too (the folder is the
/// same), and tracking prevention is the setting's.
pub fn on_own_profile_view_created(app: &mut App, view: &wry::WebView) {
    crate::native::set_tracking(view, app.settings.value.tracking.level());
    if let Some(dir) = folder_to_use(&mut app.settings) {
        crate::native::set_download_folder(view, &dir);
    }
    refresh_folder(app);
}

/// A content webview was made: sets the download folder and the tracking
/// prevention level if they waited for one.
pub fn on_view_created(app: &mut App) {
    if app.settings.folder_pending {
        apply_folder(app);
    }
    if app.settings.tracking_pending {
        apply_tracking(app);
    }
}

/// What the settings page is told.
#[derive(Serialize)]
struct View<'a> {
    engine: &'a str,
    /// The added engine's name and address, both empty without one.
    custom_name: &'a str,
    custom_url: &'a str,
    startup: &'a str,
    autofill: bool,
    save_passwords: bool,
    folder: &'a str,
    tracking: &'a str,
    home: &'a str,
    https_only: bool,
    strip_params: bool,
    gpc: bool,
    webrtc: &'a str,
    exit_clear: bool,
    exit_history: bool,
    exit_cookies: bool,
    exit_cache: bool,
    #[serde(flatten)]
    look: LookView<'a>,
    bookmarks_bar: &'a str,
    toolbar: Toolbar,
    language: &'a str,
    updates: bool,
    sleep_tabs: &'a str,
    ctrl_tab_recent: bool,
    vertical_tabs: bool,
    /// The running version, shown under "Updates".
    version: &'a str,
    /// WebView2's own folder, shown when `folder` is empty.
    default_folder: &'a str,
    /// The part of the page shown (`Section::id`), which the tab keeps.
    section: &'a str,
    default_zoom: DefaultZoom,
    confirm_close: bool,
    ask_download: bool,
    /// The zoom levels to choose from, in percent.
    zoom_levels: Vec<u16>,
    /// A short code for the page to word (never text from here).
    status: &'a str,
    /// A private window's page has no "Clear browsing data" and no "Delete all
    /// saved passwords".
    private: bool,
    /// "Open Taser when Windows starts", as the registry has it
    /// (`autostart::Status::id`), and the program of another copy.
    signin: &'a str,
    signin_other: &'a str,
    /// "Make Taser the default browser", as Windows has it
    /// (`default_browser::Status::id`), and the program of another copy.
    default_browser: &'a str,
    default_other: &'a str,
    sites: site_list::View<'a>,
    /// None in a private window, which has no containers.
    containers: Option<containers::View<'a>>,
    shortcuts: shortcut_page::View,
}

/// What a page that offers the look's choices is told of them: the settings
/// page (part of its `View`) and the "Customize" panel (`customize`).
#[derive(Serialize)]
pub(crate) struct LookView<'a> {
    appearance: &'a str,
    theme: &'a str,
    /// The own colour as `#rrggbb`.
    theme_color: String,
    corners: &'a str,
    density: &'a str,
    /// The gallery: each wallpaper's id and name.
    wallpapers: Vec<(&'static str, &'static str)>,
    /// The ready themes' colours, for the dots beside their names.
    swatches: Vec<(&'a str, String)>,
    newtab: newtab_look::View<'a>,
}

impl LookView<'_> {
    /// Without your own new tab shortcuts, which the panel has no use for.
    pub(crate) fn without_shortcuts(self) -> Self {
        Self { newtab: self.newtab.without_shortcuts(), ..self }
    }
}

pub(crate) fn look_view(s: &State) -> LookView<'_> {
    LookView {
        appearance: s.value.appearance.id(),
        theme: s.value.theme.id(),
        theme_color: s.value.theme_color.hex(),
        corners: s.value.corners.id(),
        density: s.value.density.id(),
        wallpapers: wallpaper::choices(),
        swatches: ThemeId::ALL
            .iter()
            .filter_map(|t| Some((t.id(), t.preset()?.hex())))
            .chain(s.value.newtab.seed().map(|c| (ThemeId::Background.id(), c.hex())))
            .collect(),
        newtab: newtab_look::view(&s.value.newtab, &s.new_tab),
    }
}

/// What tab `tab` of window `win` is told, as the script that draws it. None
/// for a tab that is not a settings tab.
fn view_script(
    app: &App,
    win: &Win,
    tab: TabId,
    default: &default_browser::Status,
    keep: bool,
    status: &str,
) -> Option<String> {
    let section = win.tabs.get(tab)?.settings_section()?;
    let s = &app.settings;
    // Read each time the page is drawn: the registry is the truth.
    let signin = autostart::this_exe()
        .map_or(autostart::Status::Unreadable, |exe| autostart::status(&autostart::Keys::current(), &exe));
    let view = View {
        engine: s.value.engine.id(),
        custom_name: s.value.custom_engine.as_ref().map_or("", CustomEngine::name),
        custom_url: s.value.custom_engine.as_ref().map_or("", CustomEngine::url),
        startup: s.value.startup.id(),
        autofill: s.value.autofill,
        save_passwords: s.value.save_passwords,
        folder: s.shown_folder(tab),
        tracking: s.value.tracking.id(),
        home: &s.value.home,
        https_only: s.value.https_only,
        strip_params: s.value.strip_params,
        gpc: s.value.gpc,
        webrtc: s.value.webrtc.id(),
        exit_clear: s.value.exit_clear,
        exit_history: s.value.exit_clear_history,
        exit_cookies: s.value.exit_clear_cookies,
        exit_cache: s.value.exit_clear_cache,
        look: look_view(s),
        bookmarks_bar: s.value.bookmarks_bar.id(),
        toolbar: s.value.toolbar,
        language: s.value.language.id(),
        updates: s.value.update_check,
        sleep_tabs: s.value.sleep_tabs.id(),
        ctrl_tab_recent: s.value.ctrl_tab_recent,
        vertical_tabs: s.value.vertical_tabs,
        version: env!("CARGO_PKG_VERSION"),
        default_folder: s.system_dir.as_deref().unwrap_or(""),
        section: section.id(),
        default_zoom: s.value.default_zoom,
        confirm_close: s.value.confirm_close,
        ask_download: s.value.ask_download,
        zoom_levels: ZOOM_STEPS.iter().map(|&f| zoom_percent(f)).collect(),
        status,
        private: win.private,
        signin: signin.id(),
        signin_other: signin.other(),
        default_browser: default.id(),
        default_other: default.other(),
        sites: s.sites.view(win.private),
        containers: (!win.private).then(|| app.containers.view()),
        shortcuts: s.key_edit.view(&s.value.shortcuts, tab),
    };
    let json = serde_json::to_string(&view).ok()?;
    Some(format!("xbs.show({json},{keep})"))
}

/// The data of a container deleted from settings tab `tab` is gone, or could
/// not be deleted yet: that tab's page is told, if it is still open.
pub fn on_container_purged(app: &App, tab: TabId, gone: bool) {
    render_tab(app, tab, true, if gone { "container-deleted" } else { "container-delete-later" });
}

/// Draws the settings in tab `tab`'s page, wherever the tab is. `keep`: an
/// update of a page that is up (it keeps what is being typed and where the
/// keyboard is) rather than a first drawing.
fn render_tab(app: &App, tab: TabId, keep: bool, status: &str) {
    let default = default_browser::status();
    for (_, win) in app.wins.iter() {
        if let Some(js) = view_script(app, win, tab, &default, keep, status)
            && let Some((_, view)) = win.views.iter().find(|(id, _)| *id == tab)
        {
            let _ = view.evaluate_script(&js);
        }
    }
}

/// Draws the settings in every settings tab of every window, and in the
/// "Customize" panel where one is up: a setting changed in one is seen in the
/// others. `status` is told to tab `from` only (or to the panel beside it),
/// the one the user is working in.
pub(crate) fn render_all(app: &App, from: TabId, status: &str) {
    crate::customize::render(app, from, status);
    // The same for every page: read once.
    let default = default_browser::status();
    for (_, win) in app.wins.iter() {
        for id in win.tabs.settings_tabs() {
            let status = if id == from { status } else { "" };
            if let Some(js) = view_script(app, win, id, &default, true, status)
                && let Some((_, view)) = win.views.iter().find(|(v, _)| *v == id)
            {
                let _ = view.evaluate_script(&js);
            }
        }
    }
}

/// The tab column's resize grip and collapse button: nothing without a
/// column. The column is the profile's, so a change is saved (off this
/// thread, the newest only: `store`) and every window takes it.
pub fn on_side_command(app: &mut App, cmd: SideCmd) {
    let settings = &mut app.settings.value;
    if !settings.vertical_tabs {
        return;
    }
    match cmd {
        SideCmd::Width(px) => {
            let px = px.clamp(SIDE_MIN, SIDE_MAX);
            if settings.side_collapsed || std::mem::replace(&mut settings.side_width, px) == px {
                return;
            }
        }
        SideCmd::Collapse => settings.side_collapsed = !settings.side_collapsed,
    }
    app.settings.save();
    app.each_window(|app| {
        app.layout();
        app.mark_dirty();
    });
}

/// Ctrl+Shift+B (`bookmarks`): saved, and shown in every open settings tab.
pub fn set_bookmarks_bar(app: &mut App, bar: BookmarksBar) {
    app.settings.value.bookmarks_bar = bar;
    app.settings.save();
    render_pages(app);
}

/// "Don't ask again", ticked in the close question (`close_ask`).
pub fn stop_asking_before_close(app: &mut App) {
    app.settings.value.confirm_close = false;
    app.settings.save();
    render_pages(app);
}

/// Every open settings tab draws a change made outside them.
fn render_pages(app: &mut App) {
    let pages: Vec<TabId> = app.wins.iter().flat_map(|(_, w)| w.tabs.settings_tabs()).collect();
    for id in pages {
        render_tab(app, id, true, "");
    }
}

/// The menu's "Settings" and the address `taser://settings[/section]`: the
/// settings tab of this window, made when there is none (a second one is not
/// made), shown, and at `section` if one was asked for. It is the same page
/// in a private window: the settings are the browser's.
pub fn open(app: &mut App, section: Option<Section>) {
    open_at(app, section, Placement::End);
}

/// `open`, a new tab going to `place` (a reopened one goes back where it was).
pub fn open_at(app: &mut App, section: Option<Section>, place: Placement) {
    // The menu or a list may be up over the page, and the strip must show.
    crate::overlay::close(app);
    if app.win().fullscreen.on() {
        crate::page_tools::leave_fullscreen(app);
    }
    let id = match app.win().tabs.settings_tab() {
        Some(id) => id,
        None => match app.open_tab(crate::url::SETTINGS_URL, place, true) {
            Ok(id) => id,
            Err(e) => {
                log!("cannot open the settings: {e}");
                return;
            }
        },
    };
    app.activate(id);
    if let Some(section) = section {
        app.win_mut().tabs.set_section(id, section);
        // (A page that is still loading draws the section when it is ready.)
        render_tab(app, id, true, "");
        read_sites(app, section);
    }
    app.focus_after_switch();
}

/// The page of settings tab `tab` has loaded (it said `st-ready`): draws it,
/// at the section the tab is at.
fn on_ready(app: &mut App, tab: TabId) {
    app.settings.key_edit.forget(tab);
    let language = app.settings.language_notice.take_if(|t| *t == tab).is_some();
    render_tab(app, tab, false, if language { "language-ok" } else { "" });
    if let Some(section) = app.win().tabs.get(tab).and_then(|t| t.settings_section()) {
        read_sites(app, section);
    }
    #[cfg(feature = "selftest")]
    crate::selftest::settings_page_ready(app, tab);
}

/// The list of sites is read when its part of the page is shown.
fn read_sites(app: &mut App, section: Section) {
    if section == Section::Sites && !app.win().private {
        site_list::refresh(app);
    }
}

/// Draws every settings tab again, for what changed under them.
pub fn redraw(app: &App) {
    for (_, win) in app.wins.iter() {
        for id in win.tabs.settings_tabs() {
            render_tab(app, id, true, "");
        }
    }
}

/// Tells tab `tab` how removing a site's permissions or data went (`code`,
/// for the page to word).
pub fn on_site(app: &App, tab: TabId, code: &'static str, origin: &str) {
    let Ok(origin) = serde_json::to_string(origin) else { return };
    for (_, win) in app.wins.iter() {
        // Not a tab that has since gone to a web address: it keeps its id,
        // and the site named here is no business of that page's.
        if win.tabs.get(tab).and_then(|t| t.settings_section()).is_some()
            && let Some((_, view)) = win.views.iter().find(|(id, _)| *id == tab)
        {
            let _ = view.evaluate_script(&format!("xbs.site(\"{code}\",{origin})"));
        }
    }
}

/// "Clear browsing data" has finished (`true`: all of it): the tab that asked
/// is told, and says so.
pub fn on_cleared(app: &mut App, ok: bool) {
    app.settings.scratch.clear();
    // Once: a later clear from the history list tells no settings tab.
    let Some(tab) = app.settings.clear_tab.take() else { return };
    for (_, win) in app.wins.iter() {
        if let Some((_, view)) = win.views.iter().find(|(id, _)| *id == tab) {
            let _ = view.evaluate_script(&format!("xbs.cleared({ok})"));
        }
    }
}

/// Deletes every password WebView2 saved, in the default profile and in the
/// containers'. A second ask while one is under way is answered by its answer.
fn delete_passwords(app: &mut App, tab: TabId) {
    if let Some(running) = &mut app.settings.password_delete {
        running.tab = tab;
        return;
    }
    let proxy = app.proxy().clone();
    let done = move |ok| {
        let _ = proxy.send_event(UserEvent::PasswordsDeleted(ok));
    };
    let scratch = crate::exit_clear::clear_all_profiles(app, crate::native::ClearKinds::PASSWORDS, None, done);
    app.settings.password_delete = Some(PasswordDelete { tab, _scratch: scratch });
}

/// "Delete all saved passwords" has finished (`true`: in every profile): the
/// tab that asked is told, and says so.
pub fn on_passwords_deleted(app: &mut App, ok: bool) {
    let Some(PasswordDelete { tab, .. }) = app.settings.password_delete.take() else { return };
    render_tab(app, tab, true, if ok { "passwords-deleted" } else { "passwords-delete-failed" });
}

/// Messages from the settings page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCmd {
    Engine(Engine),
    /// "Your own search engine": add or replace it. Checked as the message is
    /// read (`CustomEngine::new`), so only what passed can be kept.
    CustomEngine(Result<CustomEngine, search::Invalid>),
    /// Forget the added engine.
    CustomEngineRemove,
    Startup(Startup),
    Autofill(bool),
    /// "Offer to save passwords".
    SavePasswords(bool),
    /// A folder to download to; empty goes back to WebView2's own.
    Folder(String),
    Tracking(Tracking),
    /// A home address as typed; empty goes back to the new tab page.
    Home(String),
    HttpsOnly(bool),
    StripParams(bool),
    Gpc(bool),
    /// Saved only: the browser process takes it at its next start.
    WebRtc(WebRtc),
    /// "Clear browsing data on exit" and its three kinds.
    ExitClear(bool),
    ExitHistory(bool),
    ExitCookies(bool),
    ExitCache(bool),
    /// "Appearance".
    Appearance(Appearance),
    /// "Theme color": a ready one, or the own colour.
    Theme(ThemeId),
    /// The own colour, which chooses it too; None for text that is no colour.
    ThemeColour(Option<Rgb>),
    /// "Corners".
    Corners(Corners),
    /// "Density".
    Density(Density),
    /// "Bookmarks bar".
    BookmarksBar(BookmarksBar),
    /// The theme colour and the corners "Back to default" (not light or dark).
    ThemeReset,
    /// "Language": the interface language, at once.
    Language(LanguageChoice),
    /// "Check for new versions once a day".
    Updates(bool),
    /// "Put unused tabs to sleep".
    SleepTabs(Sleep),
    /// "Ctrl+Tab goes to the tab used last".
    CtrlTabRecent(bool),
    /// "Default zoom".
    Zoom(DefaultZoom),
    /// "Ask before closing several tabs".
    ConfirmClose(bool),
    /// "Always ask where to save files".
    AskDownload(bool),
    /// The tabs down the left of the window instead of along the top.
    VerticalTabs(bool),
    /// The page has loaded and wants drawing.
    Ready,
    /// A part of the page was picked in its sidebar.
    Section(Section),
    /// "Clear browsing data", after the page asked to be sure.
    ClearData(ClearRange),
    /// "Delete all saved passwords", after the page asked to be sure.
    DeletePasswords,
    /// The page is shown again: it is drawn anew. It names no section, as
    /// Rust may have chosen another since the page was last drawn.
    Shown,
    /// "Open Taser when Windows starts".
    SignIn(bool),
    /// "Make Taser the default": open Windows' Default apps page at Taser.
    DefaultBrowser,
    /// Remove every saved permission of a listed site.
    SiteReset(String),
    /// Delete a listed site's data, after the page asked to be sure.
    SiteClear(String),
    /// Add, rename, recolour or delete a container.
    Container(ContainerCmd),
    /// "Keyboard shortcuts".
    Key(KeyCmd),
    /// The "New tab page" section.
    NewTab(NewTabCmd),
    /// "Toolbar buttons".
    Toolbar(ToolbarCmd),
}

impl SettingsCmd {
    pub const NAMES: &[&str] = &[
        "st-engine",
        "st-custom",
        "st-customremove",
        "st-startup",
        "st-autofill",
        "st-passwords",
        "st-folder",
        "st-tracking",
        "st-home",
        "st-https",
        "st-strip",
        "st-gpc",
        "st-webrtc",
        "st-exitclear",
        "st-exithistory",
        "st-exitcookies",
        "st-exitcache",
        "st-appearance",
        "st-theme",
        "st-themecolor",
        "st-corners",
        "st-density",
        "st-bmbar",
        "st-themereset",
        "st-language",
        "st-updates",
        "st-sleep",
        "st-recenttabs",
        "st-zoom",
        "st-closeask",
        "st-askdownload",
        "st-vertical",
        "st-ready",
        "st-section",
        "st-clear",
        "st-delpasswords",
        "st-shown",
        "st-signin",
        "st-default",
        "st-sitereset",
        "st-siteclear",
        "st-cadd",
        "st-cname",
        "st-ccolor",
        "st-cdel",
        "st-keychange",
        "st-keyoff",
        "st-keyreset",
        "st-keyresetall",
        "st-keytake",
        "st-keycancel",
        "st-keyplain",
        "st-ntbg",
        "st-ntcolor",
        "st-ntwall",
        "st-ntbehind",
        "st-ntshow",
        "st-ntrows",
        "st-ntpick",
        "st-ntnopic",
        "st-ntadd",
        "st-ntedit",
        "st-ntmove",
        "st-ntdel",
        "st-ntreset",
        "st-tbshow",
        "st-tbmove",
        "st-tbreset",
    ];

    /// Whether it ends a wait for new shortcut keys. The shortcut commands see
    /// to that themselves, and a page drawn again (shown after Alt+Tab, or
    /// loaded: `KeyEdit::forget`) does not.
    fn ends_key_wait(&self) -> bool {
        !matches!(self, Self::Key(_) | Self::Shown | Self::Ready)
    }

    /// The command a message from the settings page is: `name` or `name:arg`.
    /// Anything unknown or malformed is None.
    pub fn parse_message(msg: &str) -> Option<Self> {
        let (name, arg) = match msg.split_once(':') {
            Some((n, a)) => (n, Some(a)),
            None => (msg, None),
        };
        if !Self::NAMES.contains(&name) {
            return None;
        }
        Self::parse(name, arg)
    }

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        if KeyCmd::NAMES.contains(&name) {
            return KeyCmd::parse(name, arg).map(Self::Key);
        }
        let Some(arg) = arg else {
            return match name {
                "st-ready" => Some(Self::Ready),
                "st-delpasswords" => Some(Self::DeletePasswords),
                "st-shown" => Some(Self::Shown),
                "st-default" => Some(Self::DefaultBrowser),
                "st-customremove" => Some(Self::CustomEngineRemove),
                "st-themereset" => Some(Self::ThemeReset),
                "st-tbreset" => ToolbarCmd::parse(name, None).map(Self::Toolbar),
                _ => NewTabCmd::parse(name, None).map(Self::NewTab),
            };
        };
        Some(match (name, arg) {
            ("st-engine", a) => Self::Engine(Engine::from_id(a)?),
            // The name, a new line, the address.
            ("st-custom", a) if a.chars().count() <= search::MAX_NAME + 1 + search::MAX_TEMPLATE => {
                let (name, url) = a.split_once('\n')?;
                Self::CustomEngine(CustomEngine::new(name, url))
            }
            ("st-clear", a) => Self::ClearData(ClearRange::from_id(a)?),
            ("st-startup", a) => Self::Startup(Startup::from_id(a)?),
            ("st-autofill", "1") => Self::Autofill(true),
            ("st-autofill", "0") => Self::Autofill(false),
            ("st-passwords", a) => Self::SavePasswords(switch(a)?),
            ("st-folder", a) if a.chars().count() <= MAX_DIR => Self::Folder(a.to_string()),
            ("st-tracking", a) => Self::Tracking(Tracking::from_id(a)?),
            ("st-home", a) if a.chars().count() <= MAX_HOME => Self::Home(a.to_string()),
            ("st-https", a) => Self::HttpsOnly(switch(a)?),
            ("st-strip", a) => Self::StripParams(switch(a)?),
            ("st-gpc", a) => Self::Gpc(switch(a)?),
            ("st-webrtc", a) => Self::WebRtc(WebRtc::from_id(a)?),
            ("st-exitclear", a) => Self::ExitClear(switch(a)?),
            ("st-exithistory", a) => Self::ExitHistory(switch(a)?),
            ("st-exitcookies", a) => Self::ExitCookies(switch(a)?),
            ("st-exitcache", a) => Self::ExitCache(switch(a)?),
            ("st-appearance", a) => Self::Appearance(Appearance::from_id(a)?),
            ("st-theme", a) => Self::Theme(ThemeId::from_id(a)?),
            // No longer than the field it is typed in.
            ("st-themecolor", a) if a.chars().count() <= MAX_COLOUR => Self::ThemeColour(Rgb::parse(a)),
            ("st-corners", a) => Self::Corners(Corners::from_id(a)?),
            ("st-density", a) => Self::Density(Density::from_id(a)?),
            ("st-bmbar", a) => Self::BookmarksBar(BookmarksBar::from_id(a)?),
            ("st-language", a) => Self::Language(LanguageChoice::from_id(a)?),
            ("st-updates", a) => Self::Updates(switch(a)?),
            ("st-sleep", a) => Self::SleepTabs(Sleep::from_id(a)?),
            ("st-recenttabs", a) => Self::CtrlTabRecent(switch(a)?),
            ("st-zoom", a) => Self::Zoom(DefaultZoom::from_percent(a.parse().ok()?)?),
            ("st-closeask", a) => Self::ConfirmClose(switch(a)?),
            ("st-askdownload", a) => Self::AskDownload(switch(a)?),
            ("st-vertical", a) => Self::VerticalTabs(switch(a)?),
            ("st-section", a) => Self::Section(Section::from_id(a)?),
            ("st-signin", a) => Self::SignIn(switch(a)?),
            ("st-sitereset", a) if site_list::is_site(a) => Self::SiteReset(a.to_string()),
            ("st-siteclear", a) if site_list::is_site(a) => Self::SiteClear(a.to_string()),
            ("st-cadd" | "st-cname" | "st-ccolor" | "st-cdel", a) => Self::Container(ContainerCmd::parse(name, a)?),
            (name, a) if name.starts_with("st-nt") => Self::NewTab(NewTabCmd::parse(name, Some(a))?),
            ("st-tbshow" | "st-tbmove", a) => Self::Toolbar(ToolbarCmd::parse(name, Some(a))?),
            _ => return None,
        })
    }
}

/// A switch's "1" or "0".
fn switch(a: &str) -> Option<bool> {
    match a {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// A language was picked that is not the one in use. What Rust draws now is
/// in the new language already; the rest is loaded again: the blank tabs'
/// pages take their text anew, every settings tab gets its title and its
/// page again (the page reads its text at load; the one that asked says
/// "language-ok" when it is back, `on_ready`), and every window's strip is
/// reloaded, with the overlay, which is made again on next use. An error
/// page already in a tab is a finished document and keeps its text until the
/// tab is reloaded.
fn reload_for_language(app: &mut App, asked: TabId) {
    crate::newtab::refresh(app);
    app.settings.language_notice = Some(asked);
    let title = i18n::t("settings.title");
    for (_, win) in app.wins.iter_mut() {
        win.tabs.retitle_settings(title);
        win.dirty = true;
    }
    for (_, win) in app.wins.iter() {
        for id in win.tabs.settings_tabs() {
            if let Some((_, view)) = win.views.iter().find(|(v, _)| *v == id)
                && view.reload().is_err()
            {
                log!("the page of settings tab {id} could not be loaded again for the new language");
            }
        }
    }
    app.each_window(|app| {
        if app.reload_ui().is_err() {
            log!("the strip could not be reloaded for the new language");
        }
    });
}

/// A message from the page of settings tab `tab`. Only a settings tab is
/// obeyed (the tab may have become a web page since the message was sent).
pub fn on_command(app: &mut App, tab: TabId, cmd: SettingsCmd) {
    if app.win().tabs.get(tab).and_then(|t| t.settings_section()).is_none() {
        return;
    }
    run(app, tab, cmd);
}

/// Carries out a command asked for in tab `tab`: in its settings page, or in
/// the "Customize" panel beside its new tab page (`customize`, which takes
/// only the look's).
pub(crate) fn run(app: &mut App, tab: TabId, cmd: SettingsCmd) {
    let mut status = "";
    let mut language_changed = false;
    // Another tab's page may have been the one asking: it is drawn again.
    if cmd.ends_key_wait()
        && let Some(asking) = app.settings.key_edit.cancel()
        && asking != tab
    {
        render_tab(app, asking, true, "");
    }
    let exit_changed = matches!(
        cmd,
        SettingsCmd::ExitClear(_)
            | SettingsCmd::ExitHistory(_)
            | SettingsCmd::ExitCookies(_)
            | SettingsCmd::ExitCache(_)
    );
    match cmd {
        SettingsCmd::Ready => return on_ready(app, tab),
        SettingsCmd::Key(cmd) => return shortcut_page::on_command(app, tab, cmd),
        SettingsCmd::Section(section) => {
            app.win_mut().tabs.set_section(tab, section);
            // (Not saved: where the page is is not a setting.)
            render_tab(app, tab, true, "");
            return read_sites(app, section);
        }
        SettingsCmd::Shown => {
            render_tab(app, tab, true, "");
            if let Some(section) = app.win().tabs.get(tab).and_then(|t| t.settings_section()) {
                read_sites(app, section);
            }
            return;
        }
        // (The registry's, not `settings.json`'s: nothing to save.)
        SettingsCmd::SignIn(on) => {
            let done =
                autostart::this_exe().is_some_and(|exe| autostart::set(&autostart::Keys::current(), &exe, on).is_ok());
            return render_all(app, tab, if done { "" } else { "signin-failed" });
        }
        // (The address is fixed: the page only asks.)
        SettingsCmd::DefaultBrowser => {
            let done = default_browser::open_default_apps();
            return render_all(app, tab, if done { "" } else { "default-failed" });
        }
        // The list is the normal profile's: nothing of it from a private window.
        SettingsCmd::SiteReset(_) | SettingsCmd::SiteClear(_) if app.win().private => return,
        SettingsCmd::SiteReset(origin) => return site_list::reset(app, tab, &origin),
        SettingsCmd::SiteClear(origin) => return site_list::clear(app, tab, &origin),
        // (`containers.json`'s, not `settings.json`'s: nothing to save here.)
        SettingsCmd::Container(_) if app.win().private => return,
        SettingsCmd::Container(cmd) => {
            let status = containers::on_command(app, tab, cmd);
            return render_all(app, tab, status);
        }
        // (Saved and drawn there; a private window's page has the section
        // too, as it has the look.)
        SettingsCmd::NewTab(cmd) => {
            let status = newtab_look::on_command(app, tab, cmd);
            return render_all(app, tab, status);
        }
        // Not from a private window, whose page has no button for it (a
        // command that comes anyway is not obeyed).
        SettingsCmd::ClearData(_) if app.win().private => return,
        SettingsCmd::ClearData(range) => {
            app.settings.clear_tab = Some(tab);
            return crate::overlay::clear_data(app, range);
        }
        // (The normal profile's and the containers', as above.)
        SettingsCmd::DeletePasswords if app.win().private => return,
        SettingsCmd::DeletePasswords => return delete_passwords(app, tab),
        // The added engine can be chosen only when there is one.
        SettingsCmd::Engine(Engine::Custom) if app.settings.value.custom_engine.is_none() => return,
        SettingsCmd::Engine(e) => {
            app.settings.value.engine = e;
            apply_search(app);
        }
        SettingsCmd::CustomEngine(Ok(custom)) => {
            app.settings.value.custom_engine = Some(custom);
            status = "custom-ok";
            apply_search(app);
        }
        SettingsCmd::CustomEngine(Err(search::Invalid::Name)) => status = "custom-name-bad",
        SettingsCmd::CustomEngine(Err(search::Invalid::Address)) => status = "custom-url-bad",
        SettingsCmd::CustomEngineRemove => {
            app.settings.value.custom_engine = None;
            if app.settings.value.engine == Engine::Custom {
                app.settings.value.engine = Engine::default();
            }
            status = "custom-removed";
            apply_search(app);
        }
        SettingsCmd::Startup(s) => app.settings.value.startup = s,
        SettingsCmd::Autofill(on) => {
            app.settings.value.autofill = on;
            apply_page_offers(app);
        }
        SettingsCmd::SavePasswords(on) => {
            app.settings.value.save_passwords = on;
            apply_page_offers(app);
        }
        SettingsCmd::Folder(dir) => {
            let dir = normalize_dir(dir.trim());
            // The latest request decides: an answer still on its way for an
            // earlier one changes nothing.
            app.settings.folder_choice = None;
            if dir.is_empty() {
                app.settings.value.download_dir.clear();
                status = "folder-reset";
                set_folder(app);
            } else if valid_dir(&dir) {
                // Taken, and the page told, when the disk has answered
                // (`on_folder_looked`).
                app.settings.folder_choice = Some(Choice { look: None, dir, tab });
                if look_for_request(app) {
                    return;
                }
                status = "folder-bad";
            } else {
                status = "folder-bad";
            }
        }
        SettingsCmd::Tracking(t) => {
            // The choice is kept (it is tried again at every start), but
            // the page is told it did not take.
            app.settings.value.tracking = t;
            if !apply_tracking(app) {
                status = "tracking-failed";
            }
        }
        SettingsCmd::Home(text) => {
            if text.trim().is_empty() {
                app.settings.value.home.clear();
                status = "home-reset";
            } else if let Some(home) = home_address(&text) {
                app.settings.value.home = home;
                status = "home-ok";
            } else {
                status = "home-bad";
            }
        }
        SettingsCmd::HttpsOnly(on) => {
            app.settings.value.https_only = on;
            apply_privacy(app);
        }
        SettingsCmd::StripParams(on) => {
            app.settings.value.strip_params = on;
            apply_privacy(app);
        }
        SettingsCmd::Gpc(on) => {
            app.settings.value.gpc = on;
            apply_privacy(app);
        }
        SettingsCmd::WebRtc(w) => app.settings.value.webrtc = w,
        SettingsCmd::ExitClear(on) => app.settings.value.exit_clear = on,
        SettingsCmd::ExitHistory(on) => app.settings.value.exit_clear_history = on,
        SettingsCmd::ExitCookies(on) => app.settings.value.exit_clear_cookies = on,
        SettingsCmd::ExitCache(on) => app.settings.value.exit_clear_cache = on,
        SettingsCmd::Appearance(a) => {
            // Kept even if WebView2 refused; the page is told.
            app.settings.value.appearance = a;
            if !apply_appearance(app) {
                status = "appearance-failed";
            }
        }
        SettingsCmd::Theme(id) => {
            app.settings.value.theme = id;
            apply_look(app);
        }
        SettingsCmd::ThemeColour(Some(colour)) => {
            app.settings.value.theme_color = colour;
            app.settings.value.theme = ThemeId::Custom;
            apply_look(app);
        }
        SettingsCmd::ThemeColour(None) => status = "theme-color-bad",
        SettingsCmd::Corners(corners) => {
            app.settings.value.corners = corners;
            apply_look(app);
        }
        // Each window is laid out again at the end of the pass (`sync_rows`).
        SettingsCmd::Density(density) => app.settings.value.density = density,
        SettingsCmd::BookmarksBar(bar) => app.settings.value.bookmarks_bar = bar,
        // Each window's strip is told at the end of the pass (`sync_toolbar`).
        SettingsCmd::Toolbar(cmd) => status = app.settings.value.toolbar.apply(cmd),
        // The choices only: an own color stays, for "Custom" to go back to,
        // and so does a kept picture.
        SettingsCmd::ThemeReset => {
            let default = Look::DEFAULT;
            (app.settings.value.theme, app.settings.value.corners) = (default.theme, default.corners);
            app.settings.value.newtab.reset_wallpaper();
            apply_look(app);
        }
        // Kept like the others; when the language in use is another one, the
        // pages that drew their text in the old one are loaded again below.
        SettingsCmd::Language(l) => {
            app.settings.value.language = l;
            language_changed = set_language(l);
        }
        // Off: a check under way has its answer dropped (`update`); on:
        // the timer's next tick checks if one is due.
        SettingsCmd::Updates(on) => app.settings.value.update_check = on,
        // Both are read where they are used (`sleep::tick`, `App::ctrl_tab`).
        SettingsCmd::SleepTabs(after) => app.settings.value.sleep_tabs = after,
        SettingsCmd::CtrlTabRecent(on) => app.settings.value.ctrl_tab_recent = on,
        SettingsCmd::Zoom(zoom) => {
            let old = std::mem::replace(&mut app.settings.value.default_zoom, zoom);
            crate::page_tools::apply_default_zoom(app, old);
        }
        SettingsCmd::ConfirmClose(on) => app.settings.value.confirm_close = on,
        SettingsCmd::AskDownload(on) => {
            app.settings.value.ask_download = on;
            crate::native::set_ask_download(on);
        }
        SettingsCmd::VerticalTabs(on) => {
            // (A repeat changes nothing, so nothing open is taken down.)
            if std::mem::replace(&mut app.settings.value.vertical_tabs, on) != on {
                app.each_window(crate::page_tools::on_side_changed);
            }
        }
    }
    if exit_changed {
        crate::exit_clear::on_settings_changed(app);
    }
    app.settings.save();
    if language_changed {
        reload_for_language(app, tab);
        return;
    }
    render_all(app, tab, status);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A removal or a "no" the disk did not take: the same answer set again
    /// is written.
    #[test]
    fn an_import_answer_the_disk_did_not_take_is_written_again() {
        let dir = crate::store::tests::temp_dir("import-behind");
        let file = dir.join("settings.json");
        let block = dir.join("settings.json.tmp");
        let mut state = State { store: Some(Store::new(&dir)), ..State::default() };
        let pending = |ids: &[&str]| Import {
            from: Some(crate::browsers::Browser::Chrome),
            extensions: true,
            pending: Some(ids.iter().filter_map(|id| PendingExtension::new(id, "X")).collect()),
            ..Import::default()
        };
        let (kept, removed) = ("a".repeat(32), "b".repeat(32));
        let on_disk = || std::fs::read_to_string(&file).unwrap();
        state.set_import(pending(&[&kept, &removed]));
        assert!(crate::store::flush(std::time::Duration::from_secs(5)));
        assert!(on_disk().contains(&removed));
        // A folder where the temp file goes makes the write fail.
        std::fs::create_dir(&block).unwrap();
        state.set_import(pending(&[&kept]));
        assert!(crate::store::flush(std::time::Duration::from_secs(5)));
        assert!(on_disk().contains(&removed), "the write failed");
        std::fs::remove_dir(&block).unwrap();
        state.set_import(pending(&[&kept]));
        assert!(crate::store::flush(std::time::Duration::from_secs(5)));
        assert!(!on_disk().contains(&removed), "nothing changed in memory, but the disk was behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn read(json: &str) -> Settings {
        let mut s: Settings = serde_json::from_str(json).unwrap();
        s.sanitize();
        s
    }

    /// Settings with `chosen` as the saved download folder and `C:\sys` as
    /// Windows' one; nothing is read from or written to the disk.
    fn with_folder(chosen: &str) -> State {
        let mut s = State::default();
        s.value.download_dir = chosen.into();
        s.system_dir = Some(r"C:\sys".into());
        s
    }

    /// Tab 7 asks for `dir`, as `SettingsCmd::Folder` does. Returns the number
    /// of the look started for it, if one is.
    fn ask(s: &mut State, dir: &str) -> Option<u64> {
        s.folder_choice = Some(Choice { look: None, dir: dir.into(), tab: 7 });
        start_waiting(s)
    }

    /// What `look_for_request` does when the thread starts.
    fn start_waiting(s: &mut State) -> Option<u64> {
        s.next_request()?;
        let look = s.next_look();
        s.request_looked_for(look);
        Some(look)
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn a_chosen_folder_is_taken_only_when_the_disk_says_it_is_there() {
        let mut s = with_folder("");
        let look = ask(&mut s, r"C:\gone").unwrap();
        assert_eq!(s.folder_looked(look, r"C:\gone".into(), false), (Some(7), true));
        assert_eq!(s.value.download_dir, "");
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(r"C:\sys"));

        let look = ask(&mut s, r"C:\new").unwrap();
        // Not yet: nothing changes before the answer.
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(r"C:\sys"));
        assert_eq!(s.folder_looked(look, r"C:\new".into(), true), (Some(7), true));
        assert_eq!(s.value.download_dir, r"C:\new");
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(r"C:\new"));
        assert!(s.folder_choice.is_none());
    }

    #[test]
    fn an_answer_to_an_overtaken_folder_request_changes_nothing() {
        let mut s = with_folder("");
        let first = ask(&mut s, r"C:\first").unwrap();
        assert_eq!(ask(&mut s, r"C:\second"), None);
        assert_eq!(s.folder_looked(first, r"C:\first".into(), true), (None, false));
        assert_eq!(s.value.download_dir, "");
        assert_eq!(s.found_folder(), None);
        assert!(s.folder_choice.is_some(), "still waiting");
        let second = start_waiting(&mut s).unwrap();
        // Cleared by a later request: the late answer has nobody to tell.
        s.folder_choice = None;
        assert_eq!(s.folder_looked(second, r"C:\second".into(), true), (None, false));
        assert_eq!(s.value.download_dir, "");
    }

    #[test]
    fn the_box_keeps_the_folder_asked_for_until_the_disk_answers() {
        let mut s = with_folder(r"C:\saved");
        let look = ask(&mut s, r"C:\asked").unwrap();
        assert_eq!(s.shown_folder(7), r"C:\asked");
        assert_eq!(s.shown_folder(8), r"C:\saved", "another settings tab");
        s.folder_looked(look, r"C:\asked".into(), false);
        assert_eq!(s.shown_folder(7), r"C:\saved", "refused");
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn an_older_look_answering_last_does_not_overrule_a_newer_one() {
        // The look at start hangs on a disconnected drive; it is connected
        // again and "Apply" pressed.
        let dir = r"Z:\saved";
        let mut s = with_folder(dir);
        let start = s.next_look();
        let apply = ask(&mut s, dir).unwrap();
        assert_eq!(s.folder_looked(apply, dir.into(), true), (Some(7), true));
        assert_eq!(s.folder_looked(start, dir.into(), false), (None, false));
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(dir));
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn an_older_look_answering_first_does_not_answer_a_newer_request() {
        let dir = r"Z:\saved";
        let mut s = with_folder(dir);
        let start = s.next_look();
        let apply = ask(&mut s, dir).unwrap();
        assert_eq!(s.folder_looked(start, dir.into(), false), (None, false));
        assert!(s.folder_choice.is_some(), "still waiting");
        assert_eq!(s.folder_looked(apply, dir.into(), true), (Some(7), true));
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(dir));

        let dir = r"Z:\new";
        let mut s = with_folder("");
        let first = ask(&mut s, dir).unwrap();
        assert_eq!(ask(&mut s, dir), None);
        assert_eq!(s.folder_looked(first, dir.into(), false), (None, false));
        let second = start_waiting(&mut s).unwrap();
        assert_eq!(s.folder_looked(second, dir.into(), true), (Some(7), true));
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(dir));
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn a_later_look_at_the_saved_folder_leaves_no_request_unanswered() {
        // A private or container tab has the saved folder looked for again
        // while a request waits, here for another folder.
        let (saved, slow) = (r"C:\saved", r"Z:\slow");
        let mut s = with_folder(saved);
        let asked = ask(&mut s, slow).unwrap();
        let again = s.next_look();
        assert_eq!(s.folder_looked(again, saved.into(), true), (None, true));
        assert_eq!(s.folder_looked(asked, slow.into(), true), (Some(7), true));
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(slow));

        // And here for the saved folder itself: the later look answers it.
        let mut s = with_folder(saved);
        let asked = ask(&mut s, saved).unwrap();
        let again = s.next_look();
        assert_eq!(s.folder_looked(again, saved.into(), true), (Some(7), true));
        assert_eq!(s.folder_looked(asked, saved.into(), false), (None, false));
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(saved));
    }

    #[test]
    fn one_look_for_a_request_is_under_way_and_only_the_latest_request_waits() {
        let mut s = with_folder("");
        let first = ask(&mut s, r"Z:\first").unwrap();
        assert_eq!(ask(&mut s, r"Z:\second"), None);
        assert_eq!(ask(&mut s, r"Z:\third"), None);
        assert_eq!(s.shown_folder(7), r"Z:\third");
        assert_eq!(s.next_request(), None, "the first look has not ended");
        assert_eq!(s.folder_looked(first, r"Z:\first".into(), true), (None, false));
        assert_eq!(s.next_request(), Some(r"Z:\third"));
        let third = start_waiting(&mut s).unwrap();
        assert_eq!(s.folder_looked(third, r"Z:\third".into(), true), (Some(7), true));
        assert_eq!(s.next_request(), None, "nothing waits");

        // "Reset" drops the request, not the look under way.
        let hung = ask(&mut s, r"Z:\hung").unwrap();
        s.folder_choice = None;
        assert_eq!(ask(&mut s, r"C:\next"), None);
        assert_eq!(s.folder_looked(hung, r"Z:\hung".into(), false), (None, false));
        assert_eq!(s.next_request(), Some(r"C:\next"));
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn the_saved_folder_is_used_only_while_the_last_look_found_it() {
        let dir = r"C:\saved";
        let mut s = with_folder(dir);
        s.folder_looking = Some(dir.into());
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(r"C:\sys"), "not looked for yet");
        let look = |s: &mut State, there| {
            let number = s.next_look();
            s.folder_looked(number, dir.into(), there)
        };
        assert_eq!(look(&mut s, true), (None, true));
        assert_eq!(s.folder_looking, None);
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(dir));
        assert_eq!(look(&mut s, true), (None, false), "nothing new to set");
        assert_eq!(look(&mut s, false), (None, true));
        assert_eq!(folder_to_use(&mut s).as_deref(), Some(r"C:\sys"));
        assert_eq!(s.value.download_dir, dir, "the choice is kept for when the drive is back");
    }

    #[test]
    fn the_tab_settings_read_back_and_fall_back_to_their_defaults() {
        let s = read("{}");
        assert_eq!((s.sleep_tabs, s.ctrl_tab_recent), (Sleep::Minutes30, false));
        for sleep in Sleep::ALL {
            let s = read(&format!(r#"{{"sleep_tabs":"{}","ctrl_tab_recent":true}}"#, sleep.id()));
            assert_eq!((s.sleep_tabs, s.ctrl_tab_recent), (sleep, true));
            // What is saved is the id the page sends.
            assert_eq!(serde_json::to_value(sleep).unwrap(), sleep.id());
            assert_eq!(
                SettingsCmd::parse_message(&format!("st-sleep:{}", sleep.id())),
                Some(SettingsCmd::SleepTabs(sleep))
            );
        }
        for bad in [r#"{"sleep_tabs":"1s","ctrl_tab_recent":1}"#, r#"{"sleep_tabs":5,"ctrl_tab_recent":"1"}"#] {
            let s = read(bad);
            assert_eq!((s.sleep_tabs, s.ctrl_tab_recent), (Sleep::Minutes30, false), "{bad}");
        }
        assert_eq!(Sleep::Off.after(), None);
        assert_eq!(Sleep::Minutes5.after(), Some(Duration::from_secs(300)));
        assert_eq!(Sleep::Hours2.after(), Some(Duration::from_secs(7200)));
        assert_eq!(SettingsCmd::parse_message("st-recenttabs:1"), Some(SettingsCmd::CtrlTabRecent(true)));
        for bad in ["st-sleep", "st-sleep:", "st-sleep:30", "st-recenttabs:2", "st-recenttabs"] {
            assert_eq!(SettingsCmd::parse_message(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_tab_column_settings_read_back_clamped_or_at_their_defaults() {
        let column = |json: &str| {
            let s = read(json);
            (s.vertical_tabs, s.side_width, s.side_collapsed)
        };
        assert_eq!(column("{}"), (false, 220, false));
        assert_eq!(column(r#"{"vertical_tabs":true,"side_width":300,"side_collapsed":true}"#), (true, 300, true));
        for (saved, used) in [("0", 160), ("159", 160), ("160", 160), ("400", 400), ("401", 400)] {
            assert_eq!(column(&format!(r#"{{"side_width":{saved}}}"#)).1, used, "{saved}");
        }
        // Past the field's own range: still a number, so the widest.
        assert_eq!(column(r#"{"side_width":70000}"#).1, 400);
        for bad in ["-1", "220.5", r#""300""#, "true", "null", "[300]", "{}"] {
            assert_eq!(column(&format!(r#"{{"side_width":{bad}}}"#)).1, 220, "{bad}");
        }
        for bad in [r#"{"vertical_tabs":1,"side_collapsed":"1"}"#, r#"{"vertical_tabs":"true","side_collapsed":null}"#]
        {
            assert_eq!(column(bad), (false, 220, false), "{bad}");
        }
        assert_eq!(SettingsCmd::parse_message("st-vertical:1"), Some(SettingsCmd::VerticalTabs(true)));
        assert_eq!(SettingsCmd::parse_message("st-vertical:0"), Some(SettingsCmd::VerticalTabs(false)));
        for bad in ["st-vertical", "st-vertical:", "st-vertical:2", "st-vertical:true", "st-vertical:1:1"] {
            assert_eq!(SettingsCmd::parse_message(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_home_address_is_a_web_address_the_address_bar_would_go_to() {
        assert_eq!(home_address("  example.com/x "), Some("https://example.com/x".into()));
        assert_eq!(home_address("http://intranet:8080/"), Some("http://intranet:8080/".into()));
        assert_eq!(home_address("localhost:3000"), Some("http://localhost:3000".into()));
        for bad in [
            "",
            "   ",
            "two words",
            "javascript:alert(1)",
            "file:///C:/x",
            r"C:\x",
            "about:blank",
            "about:flags",
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/p.html",
            "nodot",
            // Keyword searches are searches, however they are written.
            "@g example.com",
            "@g\texample.com",
        ] {
            assert_eq!(home_address(bad), None, "{bad:?}");
        }
        assert_eq!(home_address(&format!("https://e.com/{}", "a".repeat(MAX_HOME))), None);
        // Read back: kept only as `home_address` would have written it.
        assert_eq!(read(r#"{"home":"https://e.com/"}"#).home, "https://e.com/");
        for bad in [r#"{"home":"e.com"}"#, r#"{"home":"javascript:x"}"#, r#"{"home":5}"#, r#"{"home":"a b"}"#] {
            assert_eq!(read(bad).home, "", "{bad}");
        }
        assert_eq!(read(r#"{"startup":"home"}"#).startup, Startup::Home);
    }

    #[test]
    fn the_added_engine_is_saved_and_read_back() {
        let s = read(r#"{"engine":"custom","custom_engine":{"name":"Wiki","url":"https://a.test/w?s=%s"}}"#);
        assert_eq!(s.engine, Engine::Custom);
        assert_eq!(s.custom_engine, CustomEngine::new("Wiki", "https://a.test/w?s=%s").ok());
        assert_eq!(s.search().url("a b"), "https://a.test/w?s=a%20b");
        let saved = serde_json::to_string(&s).unwrap();
        assert!(saved.contains(r#""engine":"custom""#));
        assert!(saved.contains(r#""custom_engine":{"name":"Wiki","url":"https://a.test/w?s=%s"}"#), "{saved}");
        assert_eq!(serde_json::from_str::<Settings>(&saved).unwrap(), s);
        // Added but not chosen.
        let s = read(r#"{"engine":"bing","custom_engine":{"name":"Wiki","url":"https://a.test/%s"}}"#);
        assert_eq!(s.engine, Engine::Bing);
        assert!(s.custom_engine.is_some());
    }

    #[test]
    fn an_added_engine_that_fails_its_checks_costs_only_the_engine() {
        let long = format!(r#"{{"name":"x","url":"https://a.test/%s{}"}}"#, "a".repeat(search::MAX_TEMPLATE));
        for bad in [
            "null",
            "1",
            r#""https://a.test/%s""#,
            "[]",
            "{}",
            r#"{"name":"x"}"#,
            r#"{"url":"https://a.test/%s"}"#,
            r#"{"name":"x","url":"http://a.test/%s"}"#,
            r#"{"name":"x","url":"javascript:alert('%s')"}"#,
            r#"{"name":"x","url":"file:///C:/%s"}"#,
            r#"{"name":"x","url":"https://%s/"}"#,
            r#"{"name":"x","url":"https://u:p@a.test/%s"}"#,
            r#"{"name":"x","url":"https://xb.ui/settings.html?%s"}"#,
            r#"{"name":"x","url":"https://a.test/?q=%s&r=%s"}"#,
            r#"{"name":"a\u0000","url":"https://a.test/%s"}"#,
            r#"{"name":["x"],"url":"https://a.test/%s"}"#,
            long.as_str(),
        ] {
            let s = read(&format!(r#"{{"engine":"custom","custom_engine":{bad},"gpc":false}}"#));
            assert_eq!((s.engine, s.custom_engine, s.gpc), (Engine::DuckDuckGo, None, false), "{bad}");
        }
        // The choice alone, with no engine to go with it.
        assert_eq!(read(r#"{"engine":"custom"}"#).engine, Engine::DuckDuckGo);
    }

    #[test]
    fn the_page_adds_chooses_and_removes_an_engine() {
        let m = SettingsCmd::parse_message;
        let engine = CustomEngine::new("Wiki", "https://a.test/w?s=%s").unwrap();
        assert_eq!(m("st-custom:Wiki\nhttps://a.test/w?s=%s"), Some(SettingsCmd::CustomEngine(Ok(engine))));
        assert_eq!(m("st-engine:custom"), Some(SettingsCmd::Engine(Engine::Custom)));
        assert_eq!(m("st-customremove"), Some(SettingsCmd::CustomEngineRemove));
        // What does not pass is said so, and carries nothing to keep.
        for (message, why) in [
            ("st-custom:\nhttps://a.test/%s", search::Invalid::Name),
            ("st-custom:Wiki\n", search::Invalid::Address),
            ("st-custom:Wiki\nhttp://a.test/%s", search::Invalid::Address),
            ("st-custom:Wiki\nhttps://a.test/%s\nmore", search::Invalid::Address),
        ] {
            assert_eq!(m(message), Some(SettingsCmd::CustomEngine(Err(why))), "{message:?}");
        }
        for bad in [
            "st-custom",
            "st-custom:",
            "st-custom:Wiki",
            "st-custom:https://a.test/%s",
            "st-customremove:",
            "st-customremove:1",
            "st-engine:Custom",
        ] {
            assert_eq!(m(bad), None, "{bad:?}");
        }
        let long = "a".repeat(100_000);
        assert_eq!(m(&format!("st-custom:{long}\nhttps://a.test/%s")), None);
        assert_eq!(m(&format!("st-custom:Wiki\nhttps://a.test/%s{long}")), None);
        assert_eq!(m(&format!("st-customremove:{long}")), None);
        // Not heard on the strip's and the overlay's channel.
        for msg in ["st-custom:Wiki\nhttps://a.test/%s", "st-customremove", "st-engine:custom"] {
            assert_eq!(crate::commands::UiCommand::parse(msg), None, "{msg}");
        }
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn unc_and_relative_download_folders_are_refused() {
        assert!(!valid_dir(r"\\host\share"));
        assert!(!valid_dir("//host/share"));
        assert!(!valid_dir(r"/\host\share"));
        assert!(!valid_dir(r"\/host\share"));
        assert!(!valid_dir("relative"));
        assert!(valid_dir(r"C:\Users\x\Downloads"));
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn forward_slashes_in_a_download_folder_are_written_as_backslashes() {
        assert_eq!(normalize_dir("C:/Users/x/Downloads"), r"C:\Users\x\Downloads");
        assert_eq!(normalize_dir(r"C:\Users/x\Downloads/"), r"C:\Users\x\Downloads\");
        assert_eq!(normalize_dir(r"C:\x"), r"C:\x", "a clean path stays as it is");
        assert_eq!(normalize_dir("//server/share"), r"\\server\share");
        for (typed, kept) in [
            ("C:/x", r"C:\x"),
            ("C:/Users/x/Downloads", r"C:\Users\x\Downloads"),
            (r"C:\Users/x\Downloads", r"C:\Users\x\Downloads"),
            ("D:/", r"D:\"),
        ] {
            let dir = normalize_dir(typed);
            assert_eq!(dir, kept);
            assert!(valid_dir(&dir), "{typed}");
            assert_eq!(valid_dir(typed), !typed.contains('/'), "{typed}: only the backslash form is kept");
        }
        // Normalising does not make a refused folder valid.
        for bad in
            ["//server/share", "///server/share", "//?/C:/x", "C:x/y", "relative/dir", "/rooted", "./x", "C:/a\u{7}b"]
        {
            assert!(!valid_dir(&normalize_dir(bad)), "{bad}");
        }
        let mut s = Settings { download_dir: "C:/Users/x/Downloads".into(), ..Settings::default() };
        s.sanitize();
        assert_eq!(s.download_dir, r"C:\Users\x\Downloads", "read as the backslash form, not dropped");
        let mut s = Settings { download_dir: "//server/share".into(), ..Settings::default() };
        s.sanitize();
        assert_eq!(s.download_dir, "", "UNC stays refused");
    }

    #[test]
    fn downloads_fall_back_when_the_chosen_folder_is_not_there() {
        let dir = crate::store::tests::temp_dir("download-dirs");
        let there = dir.to_string_lossy().into_owned();
        let gone = dir.join("gone").to_string_lossy().into_owned();
        let system = Some("Windows' own".to_string());
        let pick = |chosen: Option<&str>, system: &Option<String>| {
            DownloadDirs { chosen: chosen.map(str::to_owned), system: system.clone() }.pick()
        };
        assert_eq!(pick(Some(&there), &system), Some(there.clone()));
        assert_eq!(pick(Some(&gone), &system), system);
        assert_eq!(pick(None, &system), system);
        assert_eq!(pick(Some(&gone), &None), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every field at its longest at once, in the bytes it takes in JSON, is
    /// still written and read back.
    #[cfg(windows)]
    #[test]
    fn the_longest_settings_are_still_written_and_read() {
        use crate::newtab_look::{MAX_ADDRESS, MAX_SHORTCUTS, MAX_TITLE, OwnShortcut};
        use crate::search::{MAX_NAME, MAX_TEMPLATE};
        // Four bytes each in UTF-8; a quote takes two in JSON.
        let wide = |n: usize| "\u{1F600}".repeat(n);
        let filled =
            |start: &str, fill: &str, chars: usize| format!("{start}{}", fill.repeat(chars - start.chars().count()));
        let address = filled("https://a.test/?q=", "\"", MAX_ADDRESS);
        let shortcut = OwnShortcut::new(&wide(MAX_TITLE), &address).expect("the longest shortcut");
        let template = filled("https://a.test/?q=%s", "\u{1F600}", MAX_TEMPLATE);
        let id = |n: usize| {
            format!("{}{}{}", "a".repeat(30), char::from(b'a' + (n / 16) as u8), char::from(b'a' + (n % 16) as u8))
        };
        let mut full = Settings {
            engine: Engine::Custom,
            custom_engine: Some(CustomEngine::new(&wide(MAX_NAME), &template).expect("the longest engine")),
            download_dir: filled("C:\\", "\u{1F600}", MAX_DIR),
            home: filled("https://a.test/?q=", "\u{1F600}", MAX_HOME),
            import: Import {
                from: Some(Browser::Chrome),
                bookmarks: true,
                history: true,
                extensions: true,
                tries: u8::MAX,
                pending: Some((0..MAX_PENDING).filter_map(|n| PendingExtension::new(&id(n), &wide(60))).collect()),
            },
            ..Settings::default()
        };
        full.newtab.shortcuts = vec![shortcut; MAX_SHORTCUTS];

        let dir = crate::store::tests::temp_dir("settings-longest");
        Store::<Settings>::new(&dir).save_now(&full).expect("written");
        let bytes = std::fs::metadata(dir.join(Settings::NAME)).expect("the file").len();
        // Over the limit before the shortcuts, and within the one now.
        assert!(bytes > 64 * 1024 && bytes <= Settings::MAX_BYTES, "{bytes} bytes");
        assert_eq!(Store::<Settings>::new(&dir).load().value, full);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_is_inside_another_by_windows_rules() {
        let root = r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup";
        for dir in [
            root,
            r"c:\users\X\appdata\roaming\microsoft\windows\start menu\programs\STARTUP\",
            r"C:/Users/x/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Startup//sub",
            r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\.\Startup\a\..\b",
            r"C:\Users\x\Downloads\..\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup",
            r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup.",
            r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup. \sub",
        ] {
            assert!(inside(dir, root), "{dir}");
        }
        for dir in [
            r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup2",
            r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs",
            r"C:\Users\x\Downloads",
            r"D:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup",
        ] {
            assert!(!inside(dir, root), "{dir}");
        }
        assert!(!inside(r"C:\x", ""), "no folder known, nothing refused");
    }

    #[cfg(windows)]
    #[test]
    fn the_startup_folders_are_refused_as_download_folders() {
        let folders = startup_folders();
        assert_eq!(folders.len(), 2, "{folders:?}");
        for f in folders {
            assert!(!valid_dir(f), "{f}");
            assert!(!valid_dir(&format!("{f}\\")), "{f}");
            assert!(!valid_dir(&format!("{}\\sub", f.to_uppercase())), "{f}");
            let mut s = Settings { download_dir: f.clone(), ..Settings::default() };
            s.sanitize();
            assert_eq!(s.download_dir, "", "a saved Startup folder is dropped on load");
        }
        assert!(valid_dir(&os_downloads().expect("known folder")));
    }

    #[cfg(windows)]
    #[test]
    fn the_os_downloads_folder_is_a_valid_absolute_path() {
        let d = os_downloads().expect("known folder");
        assert!(valid_dir(&d), "{d}");
    }

    #[test]
    fn a_private_window_is_never_offered_autofill_or_password_saving() {
        for (autofill, save_passwords) in [(false, false), (false, true), (true, false), (true, true)] {
            let s = Settings { autofill, save_passwords, ..Settings::default() };
            assert_eq!(s.page_offers(false), (autofill, save_passwords));
            assert_eq!(s.page_offers(true), (false, false), "whatever the settings say");
        }
    }

    #[test]
    fn the_import_answer_is_read_leniently_and_kept() {
        let s =
            read(r#"{"v":1,"import":{"from":"edge","bookmarks":true,"history":false,"extensions":true,"tries":2}}"#);
        let want = Import {
            from: Some(Browser::Edge),
            bookmarks: true,
            history: false,
            extensions: true,
            tries: 2,
            pending: None,
        };
        assert_eq!(s.import, want);
        assert_eq!(read(&serde_json::to_string(&s).unwrap()).import, want, "kept when Taser saves");
        assert_eq!(read(r#"{"v":1}"#).import, Import::default(), "a file without it imports nothing");
        // As Setup writes it: no count yet.
        assert_eq!(read(r#"{"import":{"from":"chrome","bookmarks":true}}"#).import.tries, 0);
        for bad in [r#""chrome""#, "true", "null", "7", "{}"] {
            let s = read(&format!(r#"{{"import":{bad},"engine":"bing"}}"#));
            assert!(s.import == Import::default() && s.engine == Engine::Bing, "{bad}");
        }
        let s = read(r#"{"import":{"from":"..\\x","bookmarks":"yes","history":1,"extensions":[],"tries":999}}"#);
        assert_eq!(s.import, Import::default(), "an unknown browser or value asks for nothing");
    }

    #[test]
    fn the_extensions_still_to_install_are_bounded_and_stay_a_list() {
        let id = |n: usize| {
            let letter = |v: usize| char::from(b'a' + (v % 16) as u8);
            std::iter::repeat_n('a', 30).chain([letter(n / 16), letter(n)]).collect::<String>()
        };
        let one = PendingExtension::new(&id(1), "  One\u{202e} \n two ").unwrap();
        assert_eq!((one.id(), one.name()), (id(1).as_str(), "One two"));
        assert_eq!(PendingExtension::new(&id(2), "").unwrap().name(), id(2));
        assert_eq!(PendingExtension::new(&id(3), &"x".repeat(500)).unwrap().name().chars().count(), MAX_PENDING_NAME);
        assert!(PendingExtension::new("../../evil", "Path").is_none());
        let pending =
            |list: &str| read(&format!(r#"{{"import":{{"from":"chrome","pending":{list}}}}}"#)).import.pending;
        let many: Vec<String> = (0..MAX_PENDING + 5).map(|n| format!(r#"{{"id":"{}","name":"x"}}"#, id(n))).collect();
        assert_eq!(pending(&format!("[{}]", many.join(","))).map(|l| l.len()), Some(MAX_PENDING));
        let mixed = format!(r#"[7,{{"id":"../x","name":"y"}},{{"id":"{}"}}]"#, id(4));
        assert_eq!(pending(&mixed), Some(vec![PendingExtension::new(&id(4), "").unwrap()]));
        for bad in ["null", "true", r#""all""#, "{}"] {
            assert_eq!(pending(bad), Some(Vec::new()), "{bad}: read once already, never again");
        }
        assert_eq!(read(r#"{"import":{"from":"chrome"}}"#).import.pending, None, "not read yet");
        let kept = Import { from: Some(Browser::Chrome), pending: Some(vec![one]), ..Import::default() };
        let written = serde_json::to_string(&Settings { import: kept.clone(), ..Settings::default() }).unwrap();
        assert_eq!(read(&written).import, kept);
    }

    #[test]
    fn defaults_are_duckduckgo_last_session_autofill_and_privacy_on() {
        let s = Settings::default();
        assert_eq!((s.engine, s.startup, s.autofill), (Engine::DuckDuckGo, Startup::Last, true));
        assert!(!s.save_passwords, "saving passwords is asked for, never assumed");
        assert_eq!((s.https_only, s.strip_params, s.gpc), (true, true, true));
        assert_eq!(s.download_dir, "");
        assert_eq!(s.tracking, Tracking::Balanced);
        assert_eq!(s.webrtc, WebRtc::Standard);
        assert_eq!(s.appearance, Appearance::System);
        assert_eq!(s.language, LanguageChoice::System, "Windows' own language until one is picked");
        assert!(s.update_check, "the daily update check is on");
        assert!(s.first_run_ublock, "uBlock Origin Lite on first start, unless Setup was told not to");
        // Clearing at quit is off, with every kind chosen for when it is on.
        assert!(!s.exit_clear);
        assert_eq!((s.exit_clear_history, s.exit_clear_cookies, s.exit_clear_cache), (true, true, true));
        assert_eq!(read("{}"), s);
        assert_eq!(read(r#"{"v":1}"#), s);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn reads_what_was_saved() {
        let s = read(
            r##"{"v":1,"engine":"bing","startup":"blank","autofill":false,"save_passwords":true,"download_dir":"C:\\Users\\x\\Downloads","tracking":"strict","https_only":false,"strip_params":false,"gpc":false,"webrtc":"proxy-only","exit_clear":true,"exit_clear_history":false,"exit_clear_cookies":true,"exit_clear_cache":false,"appearance":"dark","language":"tr","updates":false,"first_run_ublock":false,"theme":"custom","theme_color":"#102030","corners":"round","density":"compact","bookmarks_bar":"newtab","toolbar":{"order":["downloads","address","home","extensions"],"hidden":["home"]}}"##,
        );
        assert_eq!((s.engine, s.startup, s.autofill), (Engine::Bing, Startup::Blank, false));
        assert!(s.save_passwords);
        assert!(!s.update_check);
        assert!(serde_json::to_string(&s).unwrap().contains(r#""updates":false"#), "saved under its file name");
        assert!(!s.first_run_ublock);
        assert!(serde_json::to_string(&s).unwrap().contains(r#""first_run_ublock":false"#), "kept when Taser saves");
        assert_eq!(s.appearance, Appearance::Dark);
        assert_eq!(s.language, LanguageChoice::Turkish);
        assert!(serde_json::to_string(&s).unwrap().contains(r#""language":"tr""#), "saved by its id");
        assert_eq!((s.https_only, s.strip_params, s.gpc), (false, false, false));
        assert_eq!(s.webrtc, WebRtc::ProxyOnly);
        assert!(serde_json::to_string(&s).unwrap().contains(r#""webrtc":"proxy-only""#), "saved by its id");
        assert!(s.exit_clear);
        assert_eq!((s.exit_clear_history, s.exit_clear_cookies, s.exit_clear_cache), (false, true, false));
        assert_eq!(s.tracking, Tracking::Strict);
        assert_eq!(s.download_dir, "C:\\Users\\x\\Downloads");
        assert!(!s.toolbar.shows(crate::toolbar::Button::Home));
        assert!(
            serde_json::to_string(&s).unwrap().contains(r#""toolbar":{"order":["downloads","address","#),
            "kept when Taser saves"
        );
        let want =
            Look { theme: ThemeId::Custom, own: Rgb([0x10, 0x20, 0x30]), background: None, corners: Corners::Round };
        assert_eq!(s.look(), want);
        let again: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(again, s);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn hostile_values_cost_only_their_field() {
        let s = read(
            r#"{"engine":"evil","startup":7,"autofill":"yes","save_passwords":"yes","download_dir":"..\\x","tracking":"none","https_only":0,"strip_params":null,"gpc":"off","webrtc":"evil","exit_clear":"yes","exit_clear_history":0,"exit_clear_cookies":"off","exit_clear_cache":null,"appearance":"Dark","language":"Türkçe","updates":"off","first_run_ublock":"no","theme":"Blue","theme_color":"red","corners":1,"density":"Compact","bookmarks_bar":"newTab","toolbar":["home"]}"#,
        );
        assert_eq!(s, Settings::default(), "unknown or mistyped values read as the defaults");
        // A forward-slash folder is not hostile: it reads as its backslash form
        // and is saved so. A UNC one in forward slashes is dropped.
        let s = read(r#"{"download_dir":"C:/Users/x/Downloads"}"#);
        assert_eq!(s.download_dir, r"C:\Users\x\Downloads");
        assert!(serde_json::to_string(&s).unwrap().contains(r#""download_dir":"C:\\Users\\x\\Downloads""#));
        assert_eq!(read(r#"{"download_dir":"//server/share"}"#).download_dir, "");
        for bad in ["0", r#""false""#, "null", "[]", "{}"] {
            let s = read(&format!(r#"{{"updates":{bad},"engine":"bing"}}"#));
            assert!(s.update_check && s.engine == Engine::Bing, "{bad}: only a boolean turns the check off");
        }
        assert!(read(r#"{"update_check":false}"#).update_check, "only the file's own name counts");
        for bad in ["0", r#""false""#, r#""off""#, "null", "[]", "{}", "[false]"] {
            let s = read(&format!(r#"{{"first_run_ublock":{bad},"engine":"bing"}}"#));
            assert!(s.first_run_ublock && s.engine == Engine::Bing, "{bad}: only a boolean says no to uBlock");
        }
        assert!(read(r#"{"v":1,"engine":"bing"}"#).first_run_ublock, "a file from before Setup asked installs it");
        assert!(!read(r#"{"first_run_ublock":false}"#).first_run_ublock);
        let s = read(r#"{"engine":"google","startup":[],"autofill":false,"download_dir":{"a":1}}"#);
        assert_eq!((s.engine, s.startup, s.autofill), (Engine::Google, Startup::Last, false));
        assert_eq!(s.download_dir, "");
        // A file from before the setting reads as off.
        let s = read(r#"{"v":1,"engine":"bing","gpc":false}"#);
        assert!(!s.exit_clear);
        let s = read(r#"{"exit_clear":1}"#);
        assert!(!s.exit_clear, "only a boolean turns clearing on");
        for bad in [r#""black""#, "2", "true", "null", r#"["dark"]"#] {
            let s = read(&format!(r#"{{"appearance":{bad},"engine":"bing"}}"#));
            assert_eq!((s.appearance, s.engine), (Appearance::System, Engine::Bing), "{bad}");
        }
        for bad in [r#""fr""#, r#""TR""#, r#""tr ""#, r#""turkish""#, r#""""#, "1", "true", "null", r#"["tr"]"#, "{}"] {
            let s = read(&format!(r#"{{"language":{bad},"engine":"bing"}}"#));
            assert_eq!((s.language, s.engine), (LanguageChoice::System, Engine::Bing), "{bad}");
        }
        assert_eq!(read(r#"{"language":"en"}"#).language, LanguageChoice::English);
        for bad in [r##""#36f""##, r##""#3366ff00""##, r#""3366ff""#, "3368447", "null", "[51,102,255]", "{}"] {
            let s = read(&format!(r#"{{"theme_color":{bad},"theme":"teal","corners":"square"}}"#));
            assert_eq!(s.look(), Look { theme: ThemeId::Teal, corners: Corners::Square, ..Look::DEFAULT }, "{bad}");
        }
        // The theme that follows the background takes its colour from it, and
        // a wallpaper that is not one of ours reads as the first.
        let s = read(r#"{"theme":"background","newtab":{"background":"wallpaper","wallpaper":"evil"}}"#);
        assert_eq!(s.look().background, Some(crate::wallpaper::Wallpaper::Aurora.seed()));
        let s = read(r#"{"theme":"background","newtab":{"background":"video"}}"#);
        assert_eq!((s.theme, s.look().background), (ThemeId::Background, None));
    }

    #[test]
    fn the_first_paint_has_the_colour_kept_for_the_picture() {
        // What `State::open` paints with, before the picture has been read.
        let s = read(r##"{"theme":"background","newtab":{"background":"picture","picture_colour":"#0a141e"}}"##);
        assert_eq!(s.look().background, Some(Rgb([0x0a, 0x14, 0x1e])));
        let s = read(r#"{"theme":"background","newtab":{"background":"picture","picture_colour":"teal"}}"#);
        assert_eq!(s.look().background, None);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows folders: drive letters and UNC paths")]
    fn download_folder_must_be_a_plain_absolute_path() {
        let abs = if cfg!(windows) { "C:\\Data" } else { "/data" };
        assert!(valid_dir(abs));
        for bad in ["", "relative\\dir", "Downloads", "\u{0}", "C:\\a\u{7}b", &"C:\\".repeat(MAX_DIR)] {
            assert!(!valid_dir(bad), "{bad:?}");
        }
        let mut s = Settings { download_dir: "x\ny".into(), ..Settings::default() };
        s.sanitize();
        assert_eq!(s.download_dir, "");
    }

    #[test]
    fn engines_search_over_https() {
        for e in Engine::ALL {
            assert_eq!(e.search_url().is_none(), e == Engine::Custom, "{e:?}");
            if let Some(url) = e.search_url() {
                assert!(url.starts_with("https://") && url.ends_with("?q="), "{e:?}");
            }
            assert_eq!(Engine::from_id(e.id()), Some(e));
        }
        assert_eq!(Engine::default().search_url(), Some(crate::url::SEARCH_URL));
        assert_eq!(Engine::from_id("Google"), None);
        assert_eq!(Startup::from_id("blank"), Some(Startup::Blank));
        assert_eq!(Startup::from_id("none"), None);
    }

    #[test]
    fn tracking_levels_are_webview2_values() {
        assert_eq!(Tracking::ALL.map(Tracking::level), [0, 1, 2, 3]);
        assert_eq!(Tracking::from_id("off"), Some(Tracking::Off));
        for t in Tracking::ALL {
            assert_eq!(Tracking::from_id(t.id()), Some(t));
        }
        assert_eq!(Tracking::from_id("none"), None);
        assert_eq!(Tracking::from_id("Strict"), None);
    }

    #[test]
    fn a_webrtc_choice_is_one_of_three_or_the_standard_one() {
        for w in WebRtc::ALL {
            assert_eq!(WebRtc::from_id(w.id()), Some(w));
            assert_eq!(read(&format!(r#"{{"webrtc":"{}"}}"#, w.id())).webrtc, w, "the file has the id");
        }
        for bad in [
            r#""""#,
            r#""Hide-Local""#,
            r#""hidelocal""#,
            r#""default_public_interface_only""#,
            r#""hide-local --remote-debugging-port=9222""#,
            r#"["hide-local"]"#,
            "null",
            "1",
            "true",
        ] {
            let s = read(&format!(r#"{{"webrtc":{bad},"engine":"bing"}}"#));
            assert_eq!((s.webrtc, s.engine), (WebRtc::Standard, Engine::Bing), "{bad}");
        }
    }

    #[test]
    fn the_language_follows_windows_only_when_asked_to() {
        const TURKISH_TURKEY: u16 = 0x041F;
        const ENGLISH_US: u16 = 0x0409;
        const GERMAN: u16 = 0x0407;
        for c in LanguageChoice::ALL {
            assert_eq!(LanguageChoice::from_id(c.id()), Some(c));
        }
        assert_eq!(LanguageChoice::from_id("TR"), None);
        assert_eq!(LanguageChoice::System.resolve(TURKISH_TURKEY), Language::Turkish);
        assert_eq!(LanguageChoice::System.resolve(ENGLISH_US), Language::English);
        assert_eq!(LanguageChoice::System.resolve(GERMAN), Language::English, "no table: English");
        assert_eq!(LanguageChoice::System.resolve(0), Language::English);
        for windows in [TURKISH_TURKEY, ENGLISH_US, GERMAN, 0] {
            assert_eq!(LanguageChoice::English.resolve(windows), Language::English, "{windows:#x}");
            assert_eq!(LanguageChoice::Turkish.resolve(windows), Language::Turkish, "{windows:#x}");
        }
    }

    #[test]
    fn setting_the_language_changes_the_text_and_says_so_once() {
        assert_eq!(i18n::current(), Language::English);
        assert!(set_language(LanguageChoice::Turkish));
        assert_eq!(i18n::t("menu.settings"), "Ayarlar");
        assert!(!set_language(LanguageChoice::Turkish), "the same language again changes nothing");
        // "Same as Windows" asks Windows; a unit test's Windows is English.
        assert!(set_language(LanguageChoice::System));
        assert_eq!(i18n::t("menu.settings"), "Settings");
        assert!(!set_language(LanguageChoice::English));
    }

    #[cfg(windows)]
    #[test]
    fn windows_says_which_language_it_is_shown_in() {
        assert_ne!(crate::native::ui_language(), 0);
    }

    #[test]
    fn appearances_map_to_window_and_webview_themes() {
        for a in Appearance::ALL {
            assert_eq!(Appearance::from_id(a.id()), Some(a));
        }
        assert_eq!(Appearance::System.window_theme(), None);
        assert_eq!(Appearance::Light.window_theme(), Some(tao::window::Theme::Light));
        assert_eq!(Appearance::Dark.window_theme(), Some(tao::window::Theme::Dark));
        assert!(matches!(Appearance::System.webview_theme(), wry::Theme::Auto));
        assert!(matches!(Appearance::Light.webview_theme(), wry::Theme::Light));
        assert!(matches!(Appearance::Dark.webview_theme(), wry::Theme::Dark));
        let schemes: Vec<i32> = Appearance::ALL.iter().map(|a| a.scheme()).collect();
        assert_eq!(schemes, [0, 1, 2], "COREWEBVIEW2_PREFERRED_COLOR_SCHEME auto, light, dark");
        assert_eq!(Appearance::from_id("Dark"), None);
        assert_eq!(Appearance::from_id("auto"), None);
    }

    #[test]
    fn commands_are_a_closed_set() {
        let p = SettingsCmd::parse;
        assert_eq!(p("st-engine", Some("google")), Some(SettingsCmd::Engine(Engine::Google)));
        assert_eq!(p("st-startup", Some("blank")), Some(SettingsCmd::Startup(Startup::Blank)));
        assert_eq!(p("st-autofill", Some("0")), Some(SettingsCmd::Autofill(false)));
        assert_eq!(p("st-autofill", Some("1")), Some(SettingsCmd::Autofill(true)));
        assert_eq!(p("st-passwords", Some("0")), Some(SettingsCmd::SavePasswords(false)));
        assert_eq!(p("st-passwords", Some("1")), Some(SettingsCmd::SavePasswords(true)));
        assert_eq!(p("st-folder", Some("")), Some(SettingsCmd::Folder(String::new())));
        assert_eq!(p("st-folder", Some("C:\\a:b")), Some(SettingsCmd::Folder("C:\\a:b".into())));
        assert_eq!(p("st-tracking", Some("strict")), Some(SettingsCmd::Tracking(Tracking::Strict)));
        assert_eq!(p("st-tracking", Some("off")), Some(SettingsCmd::Tracking(Tracking::Off)));
        assert_eq!(p("st-https", Some("0")), Some(SettingsCmd::HttpsOnly(false)));
        assert_eq!(p("st-strip", Some("1")), Some(SettingsCmd::StripParams(true)));
        assert_eq!(p("st-gpc", Some("0")), Some(SettingsCmd::Gpc(false)));
        for w in WebRtc::ALL {
            assert_eq!(p("st-webrtc", Some(w.id())), Some(SettingsCmd::WebRtc(w)));
        }
        assert_eq!(p("st-exitclear", Some("1")), Some(SettingsCmd::ExitClear(true)));
        assert_eq!(p("st-exithistory", Some("0")), Some(SettingsCmd::ExitHistory(false)));
        assert_eq!(p("st-exitcookies", Some("1")), Some(SettingsCmd::ExitCookies(true)));
        assert_eq!(p("st-exitcache", Some("0")), Some(SettingsCmd::ExitCache(false)));
        for theme in ThemeId::ALL {
            assert_eq!(p("st-theme", Some(theme.id())), Some(SettingsCmd::Theme(theme)));
        }
        for corners in Corners::ALL {
            assert_eq!(p("st-corners", Some(corners.id())), Some(SettingsCmd::Corners(corners)));
        }
        for density in Density::ALL {
            assert_eq!(p("st-density", Some(density.id())), Some(SettingsCmd::Density(density)));
        }
        for bar in BookmarksBar::ALL {
            assert_eq!(p("st-bmbar", Some(bar.id())), Some(SettingsCmd::BookmarksBar(bar)));
            // The file has the same word.
            assert_eq!(serde_json::to_value(bar).unwrap(), bar.id());
        }
        assert_eq!(
            p("st-tbshow", Some("home:0")),
            Some(SettingsCmd::Toolbar(ToolbarCmd::Show(crate::toolbar::Button::Home, false)))
        );
        assert_eq!(p("st-tbreset", None), Some(SettingsCmd::Toolbar(ToolbarCmd::Reset)));
        assert_eq!(p("st-themecolor", Some("#3366ff")), Some(SettingsCmd::ThemeColour(Some(Rgb([0x33, 0x66, 0xff])))));
        assert_eq!(p("st-themereset", None), Some(SettingsCmd::ThemeReset));
        assert_eq!(p("st-appearance", Some("system")), Some(SettingsCmd::Appearance(Appearance::System)));
        assert_eq!(p("st-language", Some("system")), Some(SettingsCmd::Language(LanguageChoice::System)));
        assert_eq!(p("st-language", Some("en")), Some(SettingsCmd::Language(LanguageChoice::English)));
        assert_eq!(p("st-language", Some("tr")), Some(SettingsCmd::Language(LanguageChoice::Turkish)));
        assert_eq!(p("st-appearance", Some("dark")), Some(SettingsCmd::Appearance(Appearance::Dark)));
        assert_eq!(p("st-appearance", Some("light")), Some(SettingsCmd::Appearance(Appearance::Light)));
        assert_eq!(p("st-updates", Some("0")), Some(SettingsCmd::Updates(false)));
        assert_eq!(p("st-updates", Some("1")), Some(SettingsCmd::Updates(true)));
        for (n, a) in [
            ("st-updates", None),
            ("st-updates", Some("")),
            ("st-updates", Some("true")),
            ("st-updates", Some("1 ")),
            ("st-update", Some("1")),
            ("st-engine", None),
            ("st-engine", Some("")),
            ("st-engine", Some("yahoo")),
            ("st-startup", Some("both")),
            ("st-autofill", Some("2")),
            ("st-autofill", Some("true")),
            ("st-passwords", None),
            ("st-passwords", Some("")),
            ("st-passwords", Some("2")),
            ("st-passwords", Some("true")),
            ("st-folder", None),
            ("st-tracking", Some("none")),
            ("st-tracking", Some("")),
            ("st-https", None),
            ("st-https", Some("true")),
            ("st-strip", Some("")),
            ("st-gpc", Some("on")),
            ("st-webrtc", None),
            ("st-webrtc", Some("")),
            ("st-webrtc", Some("disable_non_proxied_udp")),
            ("st-exitclear", None),
            ("st-exitclear", Some("true")),
            ("st-exithistory", Some("")),
            ("st-exitcookies", Some("2")),
            ("st-exitcache", Some("01")),
            ("st-theme", Some("dark")),
            ("st-theme", Some("Blue")),
            ("st-theme", Some("")),
            ("st-theme", None),
            ("st-themecolor", None),
            ("st-corners", Some("rounded")),
            ("st-corners", None),
            ("st-density", Some("Compact")),
            ("st-bmbar", Some("Always")),
            ("st-bmbar", Some("")),
            ("st-bmbar", None),
            ("st-density", Some("")),
            ("st-density", None),
            ("st-themereset", Some("")),
            ("st-tbshow", None),
            ("st-tbshow", Some("menu:0")),
            ("st-tbmove", Some("address:up")),
            ("st-tbreset", Some("")),
            ("st-appearance", None),
            ("st-appearance", Some("")),
            ("st-appearance", Some("auto")),
            ("st-appearance", Some("Dark")),
            ("st-appearance", Some("dark ")),
            ("st-language", None),
            ("st-language", Some("")),
            ("st-language", Some("de")),
            ("st-language", Some("TR")),
            ("st-language", Some("tr ")),
            ("st-language", Some("turkish")),
        ] {
            assert_eq!(p(n, a), None, "{n} {a:?}");
        }
        assert_eq!(p("st-folder", Some(&"a".repeat(MAX_DIR + 1))), None);
        for n in SettingsCmd::NAMES {
            // A folder, an address and a color code are typed text: what they
            // hold is judged (and the page told) when they are handled.
            let typed = ["st-folder", "st-home", "st-themecolor"];
            assert!(p(n, Some("x")).is_none() || typed.contains(n), "{n}");
        }
        assert_eq!(p("st-themecolor", Some("x")), Some(SettingsCmd::ThemeColour(None)));
        assert_eq!(p("st-themecolor", Some("#3366ff0")), None, "longer than the field");
        // Counted in characters, as the field counts: seven that are more bytes.
        assert_eq!(p("st-themecolor", Some("kırmızı")), Some(SettingsCmd::ThemeColour(None)));
    }

    #[test]
    fn a_section_is_known_by_its_id_alone() {
        let ids: Vec<&str> = Section::ALL.iter().map(|s| s.id()).collect();
        assert_eq!(
            ids,
            [
                "appearance",
                "newtab",
                "search",
                "startup",
                "tabs",
                "containers",
                "privacy",
                "sites",
                "downloads",
                "shortcuts",
                "languages",
                "about"
            ]
        );
        for s in Section::ALL {
            assert_eq!(Section::from_id(s.id()), Some(s));
        }
        assert_eq!(Section::default(), Section::Appearance);
        for bad in ["", "Privacy", "privacy ", " privacy", "privacy/", "../privacy", "priv", "settings", "about:blank"]
        {
            assert_eq!(Section::from_id(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_clear_range_starts_that_long_ago() {
        let now = 1_000_000_000;
        assert_eq!(ClearRange::Hour.start(now), Some(now - 3600));
        assert_eq!(ClearRange::Day.start(now), Some(now - 86_400));
        assert_eq!(ClearRange::Week.start(now), Some(now - 604_800));
        assert_eq!(ClearRange::Month.start(now), Some(now - 2_419_200));
        assert_eq!(ClearRange::All.start(now), None);
        assert_eq!(ClearRange::Month.start(5), Some(0), "a clock before 1970's end");
        for r in ClearRange::ALL {
            assert_eq!(ClearRange::from_id(r.id()), Some(r));
        }
    }

    #[test]
    fn the_settings_page_may_say_ready_ask_for_a_section_and_ask_to_clear() {
        let m = SettingsCmd::parse_message;
        assert_eq!(m("st-ready"), Some(SettingsCmd::Ready));
        assert_eq!(m("st-clear:hour"), Some(SettingsCmd::ClearData(ClearRange::Hour)));
        assert_eq!(m("st-clear:all"), Some(SettingsCmd::ClearData(ClearRange::All)));
        assert_eq!(m("st-delpasswords"), Some(SettingsCmd::DeletePasswords));
        assert_eq!(m("st-section:privacy"), Some(SettingsCmd::Section(Section::Privacy)));
        assert_eq!(m("st-section:about"), Some(SettingsCmd::Section(Section::About)));
        assert_eq!(m("st-engine:bing"), Some(SettingsCmd::Engine(Engine::Bing)));
        for bad in [
            "",
            "st-ready:",
            "st-ready:1",
            "st-clear",
            "st-clear:1",
            "st-clear:All",
            "st-clear:hour ",
            "st-delpasswords:1",
            "st-delpasswords:",
            "st-clear:",
            "st-section",
            "st-section:",
            "st-section:Privacy",
            "st-section:privacy:1",
            "st-section:../x",
            "st-section:xb://ui/settings.html",
            "st-nothing",
            "st-nothing:1",
            "ov-clear-data",
            "ov-close",
            "settings",
            "st-engine",
            "ST-READY",
            " st-ready",
        ] {
            assert_eq!(m(bad), None, "{bad:?}");
        }
        // A very long message is refused by the argument's own bound, and
        // never reaches a section.
        assert_eq!(m(&format!("st-section:{}", "a".repeat(100_000))), None);
        assert_eq!(m(&format!("st-engine:{}", "a".repeat(100_000))), None);
        assert_eq!(m(&format!("st-home:{}", "a".repeat(MAX_HOME + 1))), None);
    }

    #[test]
    fn opening_at_sign_in_is_a_switch_and_a_site_is_named_by_its_origin() {
        let m = SettingsCmd::parse_message;
        assert_eq!(m("st-signin:1"), Some(SettingsCmd::SignIn(true)));
        assert_eq!(m("st-signin:0"), Some(SettingsCmd::SignIn(false)));
        assert_eq!(m("st-shown"), Some(SettingsCmd::Shown));
        // A question about shortcuts is still there after Alt+Tab and back.
        assert!(!SettingsCmd::Shown.ends_key_wait() && !SettingsCmd::Ready.ends_key_wait());
        assert!(SettingsCmd::Section(Section::About).ends_key_wait());
        assert_eq!(m("st-shown:"), None);
        assert_eq!(m("st-shown:sites"), None);
        // No argument: the address Windows is asked to open is never the page's.
        assert_eq!(m("st-default"), Some(SettingsCmd::DefaultBrowser));
        assert_eq!(m("st-default:"), None);
        assert_eq!(m("st-default:ms-settings:network"), None);
        assert_eq!(m(&format!("st-default:{}", "a".repeat(100_000))), None);
        // An origin has colons of its own: all after the first is the site.
        let origin = "https://example.com:8443".to_string();
        assert_eq!(m(&format!("st-sitereset:{origin}")), Some(SettingsCmd::SiteReset(origin.clone())));
        assert_eq!(m(&format!("st-siteclear:{origin}")), Some(SettingsCmd::SiteClear(origin)));
        for bad in [
            "st-signin",
            "st-signin:",
            "st-signin:true",
            "st-signin:1:1",
            "st-sitereset",
            "st-sitereset:",
            "st-sitereset:example.com",
            "st-sitereset:https://example.com/",
            "st-sitereset: https://example.com",
            "st-sitereset:file:///C:/x",
            "st-siteclear",
            "st-siteclear:",
            "st-siteclear:*",
            "st-siteclear:https://example.com/a",
        ] {
            assert_eq!(m(bad), None, "{bad:?}");
        }
        assert_eq!(m(&format!("st-siteclear:https://{}.com", "a".repeat(100_000))), None);
        // None of them is heard on the strip's and the overlay's channel.
        for msg in ["st-shown", "st-signin:1", "st-sitereset:https://example.com", "st-siteclear:https://example.com"] {
            assert_eq!(crate::commands::UiCommand::parse(msg), None, "{msg}");
        }
    }
}
