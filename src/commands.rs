//! The command vocabularies, all closed sets:
//! - `UiCommand`: what the trusted UI webview may ask for over IPC.
//! - `ReaderCmd`: what the reader view's page may ask for (see `reader`).
//! - `Shortcut`: what a key press may trigger. It is computed in Rust from a
//!   native key event, so content pages cannot inject one and none carries
//!   data (no URL, path or text). The one path IPC carries is `st-folder`
//!   (settings page, whose own closed set is `settings::SettingsCmd`, not a
//!   `UiCommand`), checked in Rust: absolute, no UNC.

use crate::app::SideCmd;
use crate::bookmarks::{BookmarkCmd, BookmarkKey};
use crate::close_ask::CloseAskCmd;
use crate::customize::CustomizeCmd;
use crate::ext_ui::ExtCmd;
use crate::menu::MenuCmd;
use crate::overlay::OverlayCmd;
use crate::page_tools::{PageCmd, PageKey};
use crate::policy::LaunchCmd;
use crate::reading_list::ReadingCmd;
use crate::site_info::SiteCmd;
use crate::strip::{StripCmd, TabKey};
use crate::tab_groups::GroupCmd;
use crate::tabs::TabId;
use crate::workspaces::SpaceCmd;

/// Longest address bar input accepted over IPC.
pub const MAX_NAV_INPUT: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiCommand {
    Ready,
    NewTab,
    CloseTab(TabId),
    Activate(TabId),
    Navigate(String),
    /// `Navigate` into a new tab: Alt+Enter in the address bar.
    NavigateTab(String),
    Back,
    Forward,
    Reload,
    Stop,
    /// The strip's home button.
    Home,
    Minimize,
    ToggleMaximize,
    CloseWindow,
    DragWindow,
    ResizeTop(TopEdge),
    /// The address bar lost focus; return focus to the page (Esc).
    FocusContent,
    /// Reorder and mute (see `strip`).
    Strip(StripCmd),
    Group(GroupCmd),
    /// Workspaces (see `workspaces`).
    Space(SpaceCmd),
    /// The tab column's width and its collapse button (see `app`).
    Side(SideCmd),
    /// Zoom reset (see `page_tools`).
    Page(PageCmd),
    /// Suggestions and the history list (see `overlay`).
    Overlay(OverlayCmd),
    /// The star, the editor and the list (see `bookmarks`).
    Bookmark(BookmarkCmd),
    /// The reading list's panel and the tab menu's item (see `reading_list`).
    Reading(ReadingCmd),
    /// The main menu (see `menu`).
    Menu(MenuCmd),
    /// The answer to "open another application?" (see `policy`).
    Launch(LaunchCmd),
    /// The question before tabs are lost (see `close_ask`).
    CloseAsk(CloseAskCmd),
    /// The Web Store button and question (see `webstore`).
    Store(crate::webstore::StoreCmd),
    /// The extensions page and the strip's extensions button (see `ext_ui`).
    Ext(ExtCmd),
    /// The site information panel (see `site_info`).
    Site(SiteCmd),
    /// The update page (see `update::page`).
    Update(crate::update::page::UpdateCmd),
    /// The downloads page (see `downloads`).
    Downloads(crate::downloads::DlCmd),
    /// The "Customize" panel and the strip's button for it (see `customize`).
    Customize(CustomizeCmd),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopEdge {
    Left,
    Middle,
    Right,
}

impl UiCommand {
    /// Parses `name` or `name:arg`. Anything unknown or malformed is rejected.
    pub fn parse(msg: &str) -> Option<Self> {
        let (name, arg) = match msg.split_once(':') {
            Some((n, a)) => (n, Some(a)),
            None => (msg, None),
        };
        let id = || arg?.parse::<TabId>().ok();
        let cmd = match (name, arg) {
            ("ready", None) => Self::Ready,
            ("new", None) => Self::NewTab,
            ("close", Some(_)) => Self::CloseTab(id()?),
            ("activate", Some(_)) => Self::Activate(id()?),
            ("navigate", Some(text)) if text.len() <= MAX_NAV_INPUT => Self::Navigate(text.to_string()),
            ("navigate-tab", Some(text)) if text.len() <= MAX_NAV_INPUT => Self::NavigateTab(text.to_string()),
            ("back", None) => Self::Back,
            ("forward", None) => Self::Forward,
            ("reload", None) => Self::Reload,
            ("stop", None) => Self::Stop,
            ("home", None) => Self::Home,
            ("min", None) => Self::Minimize,
            ("max", None) => Self::ToggleMaximize,
            ("quit", None) => Self::CloseWindow,
            ("drag", None) => Self::DragWindow,
            ("resize", Some("n")) => Self::ResizeTop(TopEdge::Middle),
            ("resize", Some("nw")) => Self::ResizeTop(TopEdge::Left),
            ("resize", Some("ne")) => Self::ResizeTop(TopEdge::Right),
            ("focus-content", None) => Self::FocusContent,
            (
                "move" | "mute" | "pin" | "tab-menu" | "tab-close" | "tab-close-others" | "tab-close-right"
                | "tab-duplicate" | "tab-reload" | "tab-window" | "tab-to-window" | "split-open" | "split-separate"
                | "split-swap" | "split-ratio",
                Some(a),
            ) => Self::Strip(StripCmd::parse(name, a)?),
            ("side-width", Some(a)) => Self::Side(SideCmd::Width(a.parse().ok()?)),
            ("side-collapse", None) => Self::Side(SideCmd::Collapse),
            ("zoom-reset", Some(a)) => Self::Page(PageCmd::parse(name, a)?),
            (n, a) if OverlayCmd::NAMES.contains(&n) => Self::Overlay(OverlayCmd::parse(n, a)?),
            (n, a) if CustomizeCmd::NAMES.contains(&n) => Self::Customize(CustomizeCmd::parse(n, a)?),
            (n, a) if GroupCmd::NAMES.contains(&n) => Self::Group(GroupCmd::parse(n, a)?),
            (n, a) if SpaceCmd::NAMES.contains(&n) => Self::Space(SpaceCmd::parse(n, a)?),
            (n, a) if BookmarkCmd::NAMES.contains(&n) => Self::Bookmark(BookmarkCmd::parse(n, a)?),
            (n, a) if ReadingCmd::NAMES.contains(&n) => Self::Reading(ReadingCmd::parse(n, a)?),
            (n, a) if MenuCmd::NAMES.contains(&n) => Self::Menu(MenuCmd::parse(n, a)?),
            ("launch-open" | "launch-cancel" | "launch-press", None) => Self::Launch(LaunchCmd::parse(name)?),
            ("ask-shown" | "ask-close" | "ask-close-never" | "ask-cancel", None) => {
                Self::CloseAsk(CloseAskCmd::parse(name)?)
            }
            (n, None) if crate::webstore::StoreCmd::NAMES.contains(&n) => {
                Self::Store(crate::webstore::StoreCmd::parse(n)?)
            }
            (n, a) if ExtCmd::NAMES.contains(&n) => Self::Ext(ExtCmd::parse(n, a)?),
            (n, a) if SiteCmd::NAMES.contains(&n) => Self::Site(SiteCmd::parse(n, a)?),
            (n, a) if crate::update::page::UpdateCmd::NAMES.contains(&n) => {
                Self::Update(crate::update::page::UpdateCmd::parse(n, a)?)
            }
            (n, a) if crate::downloads::DlCmd::NAMES.contains(&n) => {
                Self::Downloads(crate::downloads::DlCmd::parse(n, a)?)
            }
            _ => return None,
        };
        Some(cmd)
    }
}

/// What the reader view's page may ask for, on a channel of its own: nothing
/// it sends is a `UiCommand`. A link is named by its place in the article's
/// link list, never by an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderCmd {
    /// The page is loaded: send it the article.
    Ready,
    /// Back to the page.
    Close,
    /// Link `n` in this tab.
    Link(usize),
    /// Link `n` in a new tab behind this one.
    LinkTab(usize),
}

impl ReaderCmd {
    pub fn parse(msg: &str) -> Option<Self> {
        let index = |arg: &str| {
            let digits = (1..=4).contains(&arg.len()) && arg.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| arg.parse::<usize>().ok()).flatten().filter(|&n| n < crate::reader::MAX_LINKS)
        };
        match msg.split_once(':') {
            None => match msg {
                "rd-ready" => Some(Self::Ready),
                "rd-close" => Some(Self::Close),
                _ => None,
            },
            Some(("rd-link", arg)) => index(arg).map(Self::Link),
            Some(("rd-link-tab", arg)) => index(arg).map(Self::LinkTab),
            Some(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    NewTab,
    /// Ctrl+N: another window (see `win`).
    NewWindow,
    /// Ctrl+Shift+N and the menu's "New private window": a window whose
    /// pages leave nothing behind (see `private`).
    PrivateWindow,
    /// Ctrl+Shift+Q and the menu's "Exit": quits with every window open, so the
    /// next start brings them all back (closing windows one by one keeps only
    /// the last).
    Quit,
    CloseTab,
    /// Ctrl+L, Alt+D and F6.
    FocusAddress,
    /// Ctrl+K and Ctrl+E: the address bar, for words to search for.
    FocusSearch,
    Reload,
    /// Ctrl+F5 and Ctrl+Shift+R: reload past the cache.
    HardReload,
    /// Ctrl+Shift+Delete: where browsing data is cleared.
    ClearData,
    /// Ctrl+PageDown: the tab to the right, around the end.
    NextTab,
    /// Ctrl+PageUp.
    PrevTab,
    /// Ctrl+Tab, and Ctrl+Shift+Tab (`reverse`): along the strip like the
    /// two above, or by order of use when the setting says so
    /// (`App::ctrl_tab`).
    CtrlTab {
        reverse: bool,
    },
    Back,
    Forward,
    /// Reopen, Ctrl+1..9 and keyboard reorder (see `strip`).
    Tab(TabKey),
    /// A new tab beside this one, or the pair apart (see `split_view`). No
    /// keys of its own.
    SplitView,
    /// The keyboard to the other half of the pair. No keys of its own.
    OtherPane,
    /// The next or the previous workspace, around the ends (see
    /// `workspaces`). No keys of their own.
    NextSpace,
    PrevSpace,
    /// Zoom, F11 and Esc out of fullscreen (see `page_tools`).
    Page(PageKey),
    /// Ctrl+H: the history list (see `overlay`).
    History,
    /// Ctrl+D and Ctrl+Shift+O (see `bookmarks`).
    Bookmark(BookmarkKey),
    /// Alt+F / Alt+E: the main menu (see `menu`).
    Menu,
    /// Ctrl+J: the downloads page (see `downloads`).
    Downloads,
    /// Ctrl+Shift+U: the page's article as text, and back (see `reader`).
    Reader,
    /// Ctrl+Shift+Y and the menu: the page's video into the
    /// picture-in-picture window, or out of it (see `pip`).
    PictureInPicture,
    /// Ctrl+Shift+S and the menu: a PNG of what the page shows (see
    /// `screenshot`).
    Screenshot,
}

/// Windows virtual-key codes used below (identical values on every keyboard layout).
pub mod vk {
    pub const TAB: u32 = 0x09;
    pub const DELETE: u32 = 0x2E;
    pub const D: u32 = 0x44;
    pub const PRIOR: u32 = 0x21; // Page Up
    pub const NEXT: u32 = 0x22; // Page Down
    pub const LEFT: u32 = 0x25;
    pub const RIGHT: u32 = 0x27;
    pub const E: u32 = 0x45;
    pub const F: u32 = 0x46;
    pub const H: u32 = 0x48;
    pub const J: u32 = 0x4A;
    pub const K: u32 = 0x4B;
    pub const L: u32 = 0x4C;
    pub const N: u32 = 0x4E;
    pub const Q: u32 = 0x51;
    pub const R: u32 = 0x52;
    pub const S: u32 = 0x53;
    pub const T: u32 = 0x54;
    pub const U: u32 = 0x55;
    pub const W: u32 = 0x57;
    pub const Y: u32 = 0x59;
    pub const F5: u32 = 0x74;
    pub const F6: u32 = 0x75;
    pub const BROWSER_BACK: u32 = 0xA6;
    pub const BROWSER_FORWARD: u32 = 0xA7;
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Shortcut {
    /// `from_key_in` outside fullscreen, where Esc is always the page's.
    #[cfg(any(test, feature = "selftest"))]
    pub fn from_key(vk: u32, m: Mods) -> Option<Self> {
        Self::from_key_in(vk, m, false)
    }

    /// Maps a key-down to a shortcut, by the keys in use (`keymap`). Ctrl+Alt
    /// (AltGr on e.g. Turkish layouts) never matches, so typing characters like
    /// `@` or `€` is unaffected. `esc_exits`: the window is in F11 fullscreen,
    /// where Esc leaves it (`page_tools::esc_exits_fullscreen`).
    pub fn from_key_in(vk: u32, m: Mods, esc_exits: bool) -> Option<Self> {
        crate::keymap::lookup(vk, m, esc_exits)
    }

    /// The keys Taser comes with, before the user's own (`keymap`).
    pub(crate) fn default_from_key(vk: u32, m: Mods, esc_exits: bool) -> Option<Self> {
        use vk::*;
        let ctrl_only = m.ctrl && !m.alt;
        let alt_only = m.alt && !m.ctrl;
        let none = !m.ctrl && !m.alt;
        Some(match vk {
            T if ctrl_only && !m.shift => Self::NewTab,
            N if ctrl_only && !m.shift => Self::NewWindow,
            N if ctrl_only && m.shift => Self::PrivateWindow,
            Q if ctrl_only && m.shift => Self::Quit,
            W if ctrl_only && !m.shift => Self::CloseTab,
            L if ctrl_only && !m.shift => Self::FocusAddress,
            D if alt_only && !m.shift => Self::FocusAddress,
            F6 if none && !m.shift => Self::FocusAddress,
            K | E if ctrl_only && !m.shift => Self::FocusSearch,
            DELETE if ctrl_only && m.shift => Self::ClearData,
            H if ctrl_only && !m.shift => Self::History,
            J if ctrl_only && !m.shift => Self::Downloads,
            U if ctrl_only && m.shift => Self::Reader,
            Y if ctrl_only && m.shift => Self::PictureInPicture,
            S if ctrl_only && m.shift => Self::Screenshot,
            F | E if alt_only && !m.shift => Self::Menu,
            R if ctrl_only && m.shift => Self::HardReload,
            R if ctrl_only => Self::Reload,
            F5 if ctrl_only => Self::HardReload,
            F5 if none => Self::Reload,
            TAB if ctrl_only => Self::CtrlTab { reverse: m.shift },
            NEXT if ctrl_only && !m.shift => Self::NextTab,
            PRIOR if ctrl_only && !m.shift => Self::PrevTab,
            LEFT if alt_only && !m.shift => Self::Back,
            RIGHT if alt_only && !m.shift => Self::Forward,
            BROWSER_BACK if none => Self::Back,
            BROWSER_FORWARD if none => Self::Forward,
            _ => {
                return TabKey::from_key(vk, m)
                    .map(Self::Tab)
                    .or_else(|| PageKey::from_key(vk, m, esc_exits).map(Self::Page))
                    .or_else(|| BookmarkKey::from_key(vk, m).map(Self::Bookmark));
            }
        })
    }

    /// Whether holding the key down should repeat the action.
    pub fn repeats(self) -> bool {
        match self {
            Self::NextTab | Self::PrevTab | Self::CtrlTab { .. } => true,
            Self::Tab(k) => k.repeats(),
            Self::Page(k) => k.repeats(),
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bookmarks::BookmarkKey;
    use crate::settings::SettingsCmd;
    use crate::strip::MenuAt;
    use crate::tabs::Beside;

    #[test]
    fn parses_known_commands() {
        assert_eq!(UiCommand::parse("ready"), Some(UiCommand::Ready));
        assert_eq!(UiCommand::parse("new"), Some(UiCommand::NewTab));
        assert_eq!(UiCommand::parse("close:7"), Some(UiCommand::CloseTab(7)));
        assert_eq!(UiCommand::parse("tab-window:7"), Some(UiCommand::Strip(crate::strip::StripCmd::MoveToWindow(7))));
        let to_window = crate::strip::StripCmd::MoveToOpenWindow { id: 7, to: 2 };
        assert_eq!(UiCommand::parse("tab-to-window:7:2"), Some(UiCommand::Strip(to_window)));
        assert_eq!(UiCommand::parse("tab-duplicate:7"), Some(UiCommand::Strip(crate::strip::StripCmd::Duplicate(7))));
        assert_eq!(UiCommand::parse("tab-reload:7"), Some(UiCommand::Strip(crate::strip::StripCmd::Reload(7))));
        for (name, side) in [("tab-close-others", Beside::Others), ("tab-close-right", Beside::After)] {
            let cmd = crate::strip::StripCmd::CloseBeside { id: 7, side };
            assert_eq!(UiCommand::parse(&format!("{name}:7")), Some(UiCommand::Strip(cmd)), "{name}");
        }
        assert_eq!(UiCommand::parse("activate:2"), Some(UiCommand::Activate(2)));
        assert_eq!(
            UiCommand::parse("navigate:a:b c"),
            Some(UiCommand::Navigate("a:b c".into())),
            "only the first colon splits"
        );
        assert_eq!(UiCommand::parse("navigate:"), Some(UiCommand::Navigate(String::new())));
        assert_eq!(UiCommand::parse("navigate-tab:a:b c"), Some(UiCommand::NavigateTab("a:b c".into())));
        assert_eq!(UiCommand::parse("navigate-tab:"), Some(UiCommand::NavigateTab(String::new())));
        let longest = "a".repeat(MAX_NAV_INPUT);
        assert_eq!(UiCommand::parse(&format!("navigate-tab:{longest}")), Some(UiCommand::NavigateTab(longest.clone())));
        assert_eq!(UiCommand::parse(&format!("navigate-tab:{longest}a")), None);
        assert_eq!(UiCommand::parse("resize:nw"), Some(UiCommand::ResizeTop(TopEdge::Left)));
        assert_eq!(UiCommand::parse("quit"), Some(UiCommand::CloseWindow));
        assert_eq!(UiCommand::parse("home"), Some(UiCommand::Home));
        assert_eq!(UiCommand::parse("move:4:2"), Some(UiCommand::Strip(StripCmd::Move { id: 4, to: 2, group: None })));
        assert_eq!(UiCommand::parse("mute:4"), Some(UiCommand::Strip(StripCmd::ToggleMute(4))));
        assert_eq!(UiCommand::parse("pin:4"), Some(UiCommand::Strip(StripCmd::TogglePin(4))));
        let menu = |y| Some(UiCommand::Strip(StripCmd::Menu { id: 4, at: MenuAt { x: 120, y } }));
        assert_eq!(UiCommand::parse("tab-menu:4:120"), menu(None));
        assert_eq!(UiCommand::parse("tab-menu:4:120:9"), menu(Some(9)));
        assert_eq!(UiCommand::parse("tab-close:4"), Some(UiCommand::Strip(StripCmd::Close(4))));
        assert_eq!(UiCommand::parse("zoom-reset:4"), Some(UiCommand::Page(PageCmd::ZoomReset(4))));
        for px in [0, 220, u16::MAX] {
            let width = Some(UiCommand::Side(SideCmd::Width(px)));
            assert_eq!(UiCommand::parse(&format!("side-width:{px}")), width);
        }
        assert_eq!(UiCommand::parse("side-collapse"), Some(UiCommand::Side(SideCmd::Collapse)));
        assert_eq!(
            UiCommand::parse("suggest:12:300:exa:mple"),
            Some(UiCommand::Overlay(OverlayCmd::Suggest { x: 12, w: 300, text: "exa:mple".into() }))
        );
        assert_eq!(
            UiCommand::parse("suggest-enter:youtube.com"),
            Some(UiCommand::Overlay(OverlayCmd::Enter("youtube.com".into())))
        );
        assert_eq!(UiCommand::parse("ov-delete-all"), Some(UiCommand::Overlay(OverlayCmd::DeleteAll)));
        assert_eq!(UiCommand::parse("menu-toggle"), Some(UiCommand::Menu(MenuCmd::Toggle)));
        assert_eq!(
            UiCommand::parse("menu-pick:downloads"),
            Some(UiCommand::Menu(MenuCmd::Pick(crate::menu::Item::Downloads)))
        );
        assert_eq!(UiCommand::parse("menu-pick:exit"), Some(UiCommand::Menu(MenuCmd::Pick(crate::menu::Item::Exit))));
        assert_eq!(SettingsCmd::parse_message("st-autofill:0"), Some(SettingsCmd::Autofill(false)));
        assert_eq!(SettingsCmd::parse_message("st-https:0"), Some(SettingsCmd::HttpsOnly(false)));
        assert_eq!(SettingsCmd::parse_message("st-gpc:1"), Some(SettingsCmd::Gpc(true)));
        assert_eq!(
            SettingsCmd::parse_message("st-webrtc:hide-local"),
            Some(SettingsCmd::WebRtc(crate::settings::WebRtc::HideLocal))
        );
        assert_eq!(SettingsCmd::parse_message("st-exitclear:1"), Some(SettingsCmd::ExitClear(true)));
        assert_eq!(SettingsCmd::parse_message("st-exitcache:0"), Some(SettingsCmd::ExitCache(false)));
        assert_eq!(
            SettingsCmd::parse_message("st-appearance:dark"),
            Some(SettingsCmd::Appearance(crate::settings::Appearance::Dark))
        );
        {
            use crate::settings::LanguageChoice as L;
            for (arg, want) in [("system", L::System), ("en", L::English), ("tr", L::Turkish)] {
                assert_eq!(
                    SettingsCmd::parse_message(&format!("st-language:{arg}")),
                    Some(SettingsCmd::Language(want))
                );
            }
        }
        assert_eq!(SettingsCmd::parse_message("st-updates:0"), Some(SettingsCmd::Updates(false)));
        {
            use crate::update::page::UpdateCmd;
            assert_eq!(UiCommand::parse("up-start"), Some(UiCommand::Update(UpdateCmd::Start)));
            assert_eq!(UiCommand::parse("up-cancel"), Some(UiCommand::Update(UpdateCmd::Cancel)));
            assert_eq!(UiCommand::parse("up-later"), Some(UiCommand::Update(UpdateCmd::Later)));
            assert_eq!(UiCommand::parse("up-page"), Some(UiCommand::Update(UpdateCmd::Page)));
            assert_eq!(
                UiCommand::parse("menu-pick:update"),
                Some(UiCommand::Menu(MenuCmd::Pick(crate::menu::Item::Update)))
            );
        }
        assert_eq!(SettingsCmd::parse_message("st-updates:1"), Some(SettingsCmd::Updates(true)));
        assert_eq!(UiCommand::parse("ext-actions:900"), Some(UiCommand::Ext(ExtCmd::Actions(900))));
        assert_eq!(UiCommand::parse("ext-check-updates"), Some(UiCommand::Ext(ExtCmd::CheckUpdates)));
        assert_eq!(UiCommand::parse("ext-check-updates:x"), None);
        assert_eq!(UiCommand::parse("site-info:212"), Some(UiCommand::Site(SiteCmd::Open(212))));
        assert_eq!(UiCommand::parse("si-perm:3:2"), Some(UiCommand::Site(SiteCmd::Permission { kind: 3, state: 2 })));
        assert_eq!(UiCommand::parse("si-clear"), Some(UiCommand::Site(SiteCmd::Clear)));
        assert_eq!(UiCommand::parse("si-perm:3:9"), None);
        assert_eq!(
            UiCommand::parse("ext-enable:mmbkafeccnpmgicaldnppdljpaogpjdm:0"),
            Some(UiCommand::Ext(ExtCmd::Enable { id: "mmbkafeccnpmgicaldnppdljpaogpjdm".into(), on: false }))
        );
    }

    #[test]
    fn rejects_malformed_or_unknown() {
        for bad in [
            "",
            "nope",
            "close",
            "close:",
            "close:x",
            "close:-1",
            "activate:1.5",
            "new:1",
            "ready:x",
            "resize:s",
            "resize",
            "navigate",
            "Back",
            " back",
            "move",
            "move:4",
            "move:4:x",
            "mute",
            "mute:",
            "zoom-reset",
            "zoom-reset:",
            "zoom-reset:x",
            "zoom-reset:1:2",
            "zoom",
            "zoom:1",
            "fullscreen",
            "suggest",
            "suggest:1",
            "suggest:x:1:a",
            "suggest-key:left",
            "suggest-key:enter",
            "suggest-enter",
            "ov-open:1",
            "ov-open:1:2",
            "navigate-tab",
            "ov-close:1",
            "ov-cleared:1",
            "ov-data-cleared",
            "ov-history-deleted",
            "menu-toggle:1",
            "menu-pick",
            "menu-pick:",
            "menu-pick:Find",
            "menu-pick:quit",
            "st-engine",
            "st-engine:yahoo",
            "st-startup:x",
            "st-autofill:2",
            "st-passwords",
            "st-passwords:yes",
            "st-delpasswords:1",
            "st-strip:2",
            "st-gpc",
            "st-webrtc",
            "st-webrtc:hide-local --x",
            "st-folder",
            "st-theme:dark",
            "st-exitclear",
            "st-exithistory:yes",
            "st-appearance",
            "st-appearance:",
            "st-appearance:black",
            "st-appearance:dark:1",
            "st-language",
            "st-language:",
            "st-language:de",
            "st-language:TR",
            "st-language:tr ",
            "st-language:turkish",
            "st-language:tr:1",
            "st-updates",
            "st-updates:",
            "st-updates:on",
            "st-updates:1:1",
            "up-start:",
            "up-start:99.0.0",
            "up-start:1",
            "up-cancel:x",
            "up-later:",
            "up-page:https://evil.example/",
            "up-go",
            "up-",
            "menu-pick:Update",
            "home:1",
            "Home",
            "st-home",
            "pin",
            "pin:",
            "pin:x",
            "pin:-1",
            "pin:1:2",
            "tab-menu",
            "tab-menu:4",
            "tab-menu:4:",
            "tab-menu:4:-1",
            "tab-menu:4:65536",
            "tab-menu:4:1:2:3",
            "tab-menu:4:1:65536",
            "side-width",
            "side-width:",
            "side-width:-1",
            "side-width:65536",
            "side-width:220.5",
            "side-width:220:1",
            "side-width:wide",
            "side-collapse:",
            "side-collapse:1",
            "tab-close",
            "tab-close:",
            "tab-close:x",
            "tab-close:1:2",
            "tab-duplicate",
            "tab-duplicate:x",
            "tab-reload:-1",
            "tab-close-others:",
            "tab-close-right:1:2",
            "ext-actions",
            "ext-actions:x",
            "ext-remove",
            "ext-remove:abc",
            "ext-popup:",
            "ext-timeout:1",
        ] {
            assert_eq!(UiCommand::parse(bad), None, "{bad:?}");
        }
        let huge = format!("navigate:{}", "a".repeat(MAX_NAV_INPUT + 1));
        assert_eq!(UiCommand::parse(&huge), None);
        let home = "a".repeat(crate::settings::MAX_HOME);
        assert_eq!(SettingsCmd::parse_message(&format!("st-home:{home}")), Some(SettingsCmd::Home(home.clone())));
        assert_eq!(SettingsCmd::parse_message(&format!("st-home:{home}a")), None);
        assert_eq!(SettingsCmd::parse_message("st-home:"), Some(SettingsCmd::Home(String::new())));
        // The settings page has a channel of its own: none of its commands is a
        // `UiCommand`, so the strip and the overlay cannot send one.
        for msg in [
            "st-engine:google",
            "st-ready",
            "st-clear:all",
            "st-passwords:1",
            "st-delpasswords",
            "st-section:privacy",
            "st-home:",
        ] {
            assert_eq!(UiCommand::parse(msg), None, "{msg}");
        }
    }

    const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false };
    const CTRL_SHIFT: Mods = Mods { ctrl: true, shift: true, alt: false };
    const ALT: Mods = Mods { ctrl: false, shift: false, alt: true };
    const ALTGR: Mods = Mods { ctrl: true, shift: false, alt: true };
    const NONE: Mods = Mods { ctrl: false, shift: false, alt: false };

    #[test]
    fn maps_required_shortcuts() {
        use vk::*;
        assert_eq!(Shortcut::from_key(T, CTRL), Some(Shortcut::NewTab));
        assert_eq!(Shortcut::from_key(N, CTRL), Some(Shortcut::NewWindow));
        assert_eq!(Shortcut::from_key(N, CTRL_SHIFT), Some(Shortcut::PrivateWindow));
        assert_eq!(Shortcut::from_key(N, ALTGR), None, "AltGr+N is a character");
        assert_eq!(Shortcut::from_key(N, NONE), None, "plain N types a letter");
        assert_eq!(Shortcut::from_key(Q, CTRL_SHIFT), Some(Shortcut::Quit));
        assert_eq!(Shortcut::from_key(Q, CTRL), None, "Ctrl+Q is not Exit");
        assert_eq!(Shortcut::from_key(Q, ALTGR), None, "AltGr+Q is a character (@ on Turkish layouts)");
        assert_eq!(Shortcut::from_key(Q, Mods { shift: true, ..ALTGR }), None, "AltGr+Shift+Q is a character");
        assert_eq!(Shortcut::from_key(Q, NONE), None, "plain Q types a letter");
        assert_eq!(Shortcut::from_key(W, CTRL), Some(Shortcut::CloseTab));
        assert_eq!(Shortcut::from_key(L, CTRL), Some(Shortcut::FocusAddress));
        assert_eq!(Shortcut::from_key(H, CTRL), Some(Shortcut::History));
        assert_eq!(Shortcut::from_key(H, CTRL_SHIFT), None);
        assert_eq!(Shortcut::from_key(J, CTRL), Some(Shortcut::Downloads));
        assert_eq!(Shortcut::from_key(J, CTRL_SHIFT), None);
        assert_eq!(Shortcut::from_key(J, NONE), None, "plain J types a letter");
        assert_eq!(Shortcut::from_key(U, CTRL_SHIFT), Some(Shortcut::Reader));
        assert_eq!(Shortcut::from_key(U, CTRL), None, "Ctrl+U is left to the page");
        assert_eq!(Shortcut::from_key(U, Mods { shift: true, ..ALTGR }), None, "AltGr+Shift+U is a character");
        assert!(!Shortcut::Reader.repeats(), "a held Ctrl+Shift+U toggles once");
        assert_eq!(Shortcut::from_key(Y, CTRL_SHIFT), Some(Shortcut::PictureInPicture));
        assert_eq!(Shortcut::from_key(S, CTRL_SHIFT), Some(Shortcut::Screenshot));
        for key in [Y, S] {
            assert_eq!(Shortcut::from_key(key, CTRL), None, "Ctrl+Y and Ctrl+S stay the page's");
            assert_eq!(Shortcut::from_key(key, NONE), None, "a plain letter types");
            assert_eq!(Shortcut::from_key(key, ALTGR), None, "AltGr types a character");
        }
        // A held key must not take one picture per repeat.
        assert!(!Shortcut::PictureInPicture.repeats() && !Shortcut::Screenshot.repeats());
        assert_eq!(Shortcut::from_key(F, ALT), Some(Shortcut::Menu));
        assert_eq!(Shortcut::from_key(E, ALT), Some(Shortcut::Menu));
        assert_eq!(Shortcut::from_key(F, Mods { shift: true, ..ALT }), None);
        assert_eq!(Shortcut::from_key(F, NONE), None);
        assert_eq!(Shortcut::from_key(F, ALTGR), None, "AltGr+F is a character");
        assert_eq!(Shortcut::from_key(H, NONE), None, "plain H types a letter");
        assert_eq!(Shortcut::from_key(R, CTRL), Some(Shortcut::Reload));
        assert_eq!(Shortcut::from_key(TAB, CTRL), Some(Shortcut::CtrlTab { reverse: false }));
        assert_eq!(Shortcut::from_key(TAB, CTRL_SHIFT), Some(Shortcut::CtrlTab { reverse: true }));
        assert_eq!(Shortcut::from_key(LEFT, ALT), Some(Shortcut::Back));
        assert_eq!(Shortcut::from_key(RIGHT, ALT), Some(Shortcut::Forward));
    }

    #[test]
    fn reader_messages_are_a_closed_set() {
        assert_eq!(ReaderCmd::parse("rd-ready"), Some(ReaderCmd::Ready));
        assert_eq!(ReaderCmd::parse("rd-close"), Some(ReaderCmd::Close));
        assert_eq!(ReaderCmd::parse("rd-link:0"), Some(ReaderCmd::Link(0)));
        assert_eq!(ReaderCmd::parse("rd-link-tab:999"), Some(ReaderCmd::LinkTab(999)));
        for msg in [
            "",
            "ready",
            "rd-ready:1",
            "rd-link",
            "rd-link:",
            "rd-link:-1",
            "rd-link:+1",
            "rd-link: 1",
            "rd-link:1000",
            "rd-link:99999999999999999999",
            "rd-link:https://example.com/",
            "rd-link-tab:x",
            "navigate:https://example.com/",
            "new-tab",
            "st-clear:all",
        ] {
            assert_eq!(ReaderCmd::parse(msg), None, "{msg}");
        }
        // And nothing of the reader's is a command of the strip or overlay.
        for msg in ["rd-ready", "rd-close", "rd-link:0", "rd-link-tab:0"] {
            assert_eq!(UiCommand::parse(msg), None, "{msg}");
        }
    }

    #[test]
    fn ignores_unrelated_and_altgr() {
        use vk::*;
        assert_eq!(Shortcut::from_key(T, NONE), None, "plain T types a letter");
        assert_eq!(Shortcut::from_key(T, ALTGR), None, "AltGr+T is a character");
        assert_eq!(Shortcut::from_key(L, ALTGR), None);
        assert_eq!(Shortcut::from_key(LEFT, NONE), None, "plain arrows move the caret");
        assert_eq!(Shortcut::from_key(LEFT, CTRL), None, "Ctrl+Left jumps words");
        assert_eq!(Shortcut::from_key(TAB, NONE), None, "plain Tab moves focus");
        assert_eq!(Shortcut::from_key(T, CTRL_SHIFT), Some(Shortcut::Tab(TabKey::Reopen)), "Ctrl+Shift+T reopens");
        assert_eq!(Shortcut::from_key(0x43, CTRL), None, "Ctrl+C stays copy");
    }

    #[test]
    fn altgr_never_matches_any_key() {
        // AltGr arrives as Ctrl+Alt; no virtual key may turn into a shortcut
        // with it, with or without Shift, or typing @ / € / \ would break.
        for key in 0..=0xFF_u32 {
            for shift in [false, true] {
                let m = Mods { shift, ..ALTGR };
                assert_eq!(Shortcut::from_key(key, m), None, "vk {key:#x} shift={shift}");
                assert_eq!(Shortcut::from_key_in(key, m, true), None, "vk {key:#x} shift={shift} in fullscreen");
            }
        }
    }

    #[test]
    fn maps_alternative_keys() {
        use vk::*;
        assert_eq!(Shortcut::from_key(F5, NONE), Some(Shortcut::Reload));
        assert_eq!(Shortcut::from_key(F5, Mods { shift: true, ..NONE }), Some(Shortcut::Reload));
        assert_eq!(Shortcut::from_key(F5, CTRL), Some(Shortcut::HardReload));
        assert_eq!(Shortcut::from_key(F5, CTRL_SHIFT), Some(Shortcut::HardReload));
        assert_eq!(Shortcut::from_key(R, CTRL_SHIFT), Some(Shortcut::HardReload));
        assert_eq!(Shortcut::from_key(R, ALTGR), None, "AltGr+R is a character");
        assert_eq!(Shortcut::from_key(F5, ALT), None, "Alt+F5 is not reload");
        assert_eq!(Shortcut::from_key(NEXT, CTRL), Some(Shortcut::NextTab), "Ctrl+PageDown");
        assert_eq!(Shortcut::from_key(PRIOR, CTRL), Some(Shortcut::PrevTab), "Ctrl+PageUp");
        assert_eq!(Shortcut::from_key(NEXT, NONE), None, "plain PageDown scrolls");
        assert_eq!(Shortcut::from_key(BROWSER_BACK, NONE), Some(Shortcut::Back));
        assert_eq!(Shortcut::from_key(BROWSER_FORWARD, NONE), Some(Shortcut::Forward));
    }

    #[test]
    fn address_search_and_clearing_keys() {
        use vk::*;
        let shift = Mods { shift: true, ..NONE };
        let alt_shift = Mods { alt: true, shift: true, ctrl: false };
        for (key, mods) in [(L, CTRL), (D, ALT), (F6, NONE)] {
            assert_eq!(Shortcut::from_key(key, mods), Some(Shortcut::FocusAddress), "vk {key:#x}");
        }
        for key in [K, E] {
            assert_eq!(Shortcut::from_key(key, CTRL), Some(Shortcut::FocusSearch), "vk {key:#x}");
            assert_eq!(Shortcut::from_key(key, CTRL_SHIFT), None, "vk {key:#x}");
            assert_eq!(Shortcut::from_key(key, NONE), None, "a plain letter types");
            assert_eq!(Shortcut::from_key(key, ALTGR), None, "AltGr types a character");
        }
        assert_eq!(Shortcut::from_key(E, ALT), Some(Shortcut::Menu), "Alt+E stays the menu");
        assert_eq!(Shortcut::from_key(D, ALTGR), None, "AltGr+D is a character");
        assert_eq!(Shortcut::from_key(D, alt_shift), None);
        assert_eq!(Shortcut::from_key(D, NONE), None, "plain D types a letter");
        assert_eq!(Shortcut::from_key(D, CTRL), Some(Shortcut::Bookmark(BookmarkKey::Toggle)), "Ctrl+D");
        assert_eq!(Shortcut::from_key(F6, shift), None);
        assert_eq!(Shortcut::from_key(F6, CTRL), None);
        assert_eq!(Shortcut::from_key(DELETE, CTRL_SHIFT), Some(Shortcut::ClearData));
        for mods in [NONE, shift, CTRL, ALT, ALTGR] {
            assert_eq!(Shortcut::from_key(DELETE, mods), None, "Delete stays the page's: {mods:?}");
        }
        for once in [Shortcut::FocusSearch, Shortcut::HardReload, Shortcut::ClearData] {
            assert!(!once.repeats(), "{once:?}");
        }
    }

    #[test]
    fn extra_modifiers_do_not_trigger_other_shortcuts() {
        use vk::*;
        let alt_shift = Mods { alt: true, shift: true, ctrl: false };
        let shift = Mods { shift: true, ..NONE };
        assert_eq!(Shortcut::from_key(LEFT, alt_shift), None, "Alt+Shift+Left");
        assert_eq!(Shortcut::from_key(RIGHT, alt_shift), None, "Alt+Shift+Right");
        assert_eq!(Shortcut::from_key(T, ALT), None, "Alt+T");
        assert_eq!(Shortcut::from_key(T, shift), None, "Shift+T types a capital");
        assert_eq!(Shortcut::from_key(W, CTRL_SHIFT), None, "Ctrl+Shift+W");
        assert_eq!(Shortcut::from_key(L, CTRL_SHIFT), None, "Ctrl+Shift+L");
        assert_eq!(Shortcut::from_key(TAB, ALT), None, "Alt+Tab belongs to the OS");
        assert_eq!(Shortcut::from_key(TAB, shift), None, "Shift+Tab moves focus back");
    }

    #[test]
    fn only_tab_cycling_repeats() {
        assert!(Shortcut::NextTab.repeats());
        assert!(Shortcut::CtrlTab { reverse: true }.repeats(), "a held Ctrl+Tab goes on");
        assert!(!Shortcut::CloseTab.repeats());
        assert!(!Shortcut::NewTab.repeats());
        assert!(!Shortcut::NewWindow.repeats(), "a held Ctrl+N opens one window");
        assert!(!Shortcut::PrivateWindow.repeats(), "a held Ctrl+Shift+N opens one window");
        assert!(!Shortcut::Quit.repeats());
        assert!(Shortcut::Tab(TabKey::MoveLeft).repeats());
        assert!(!Shortcut::Tab(TabKey::Reopen).repeats(), "a held Ctrl+Shift+T reopens one tab");
    }

    #[test]
    fn strip_keys_reach_the_shortcut_set() {
        use vk::*;
        assert_eq!(Shortcut::from_key(0x31, CTRL), Some(Shortcut::Tab(TabKey::Select(1))));
        assert_eq!(Shortcut::from_key(0x39, CTRL), Some(Shortcut::Tab(TabKey::Last)));
        assert_eq!(Shortcut::from_key(NEXT, CTRL_SHIFT), Some(Shortcut::Tab(TabKey::MoveRight)));
        assert_eq!(Shortcut::from_key(NEXT, CTRL), Some(Shortcut::NextTab), "Ctrl+PgDn still cycles");
        assert_eq!(Shortcut::from_key(0x31, ALTGR), None);
    }

    #[test]
    fn page_keys_reach_the_shortcut_set() {
        use crate::page_tools::keys::*;
        assert_eq!(Shortcut::from_key(OEM_PLUS, CTRL), Some(Shortcut::Page(PageKey::ZoomIn)));
        assert_eq!(Shortcut::from_key(OEM_MINUS, CTRL), Some(Shortcut::Page(PageKey::ZoomOut)));
        assert_eq!(Shortcut::from_key(ZERO, CTRL), Some(Shortcut::Page(PageKey::ZoomReset)), "Ctrl+0 is not a tab");
        assert_eq!(Shortcut::from_key(F11, NONE), Some(Shortcut::Page(PageKey::ToggleFullscreen)));
        assert_eq!(Shortcut::from_key(ESCAPE, NONE), None, "Esc stays the page's");
        assert_eq!(Shortcut::from_key_in(ESCAPE, NONE, true), Some(Shortcut::Page(PageKey::ExitFullscreen)));
        assert!(Shortcut::Page(PageKey::ZoomIn).repeats());
        assert!(!Shortcut::Page(PageKey::ToggleFullscreen).repeats(), "a held F11 toggles once");
    }

    #[test]
    fn find_print_and_devtools_keys_reach_webview2() {
        use crate::page_tools::keys::*;
        for esc in [false, true] {
            assert_eq!(Shortcut::from_key_in(F, CTRL, esc), None, "Ctrl+F opens WebView2's find bar");
            assert_eq!(Shortcut::from_key_in(P, CTRL, esc), None, "Ctrl+P opens WebView2's print preview");
            assert_eq!(Shortcut::from_key_in(F12, NONE, esc), None, "F12 is not ours (DevTools stay off)");
        }
    }

    #[test]
    fn only_esc_depends_on_fullscreen() {
        // Outside Esc, being in fullscreen changes no mapping.
        for key in (0..=0xFF_u32).filter(|&k| k != crate::page_tools::keys::ESCAPE) {
            for m in [NONE, CTRL, CTRL_SHIFT, ALT, Mods { shift: true, ..NONE }] {
                assert_eq!(Shortcut::from_key_in(key, m, true), Shortcut::from_key(key, m), "vk {key:#x} {m:?}");
            }
        }
    }
}
