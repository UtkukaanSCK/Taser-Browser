//! The "Customize" panel (`docs/features.md` "Customize"): an overlay page
//! docked at the right edge, beside the new tab page, which stays visible to
//! its left, so every choice shows at once. It has no settings of its own: a
//! choice made there is one of the settings page's commands, from a closed
//! part of them (`allowed`), and it is drawn from the part of that page's view
//! about the look (`settings::LookView`).

use serde::Serialize;
use tao::dpi::LogicalSize;

use crate::app::App;
use crate::newtab_look::NewTabCmd;
use crate::overlay::{self, Mode, Opener};
use crate::settings::{self, Section, SettingsCmd};
use crate::tabs::{Placement, TabId};
use crate::url;

/// The panel's width (logical px); a window with less room beside the tab
/// column has a narrower one.
const WIDTH: f64 = 340.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomizeCmd {
    /// The strip's button: opens the panel, or closes it.
    Toggle,
    /// "All settings": the settings tab, at "Appearance".
    AllSettings,
    /// A choice made in the panel.
    Set(SettingsCmd),
}

impl CustomizeCmd {
    pub const NAMES: &[&str] = &["cz-toggle", "cz-settings", "cz-set"];

    /// `cz-set` carries a message as the settings page would send it, and
    /// takes only those `allowed` names.
    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        Some(match (name, arg) {
            ("cz-toggle", None) => Self::Toggle,
            ("cz-settings", None) => Self::AllSettings,
            ("cz-set", Some(message)) => Self::Set(SettingsCmd::parse_message(message).filter(allowed)?),
            _ => return None,
        })
    }

    /// The strip sends its button's command; the rest come from the panel.
    pub fn sent_by_overlay(&self) -> bool {
        match self {
            Self::Toggle => false,
            Self::AllSettings | Self::Set(_) => true,
        }
    }
}

/// Whether the panel may ask for `cmd`: the look's choices and nothing else.
fn allowed(cmd: &SettingsCmd) -> bool {
    match cmd {
        SettingsCmd::Appearance(_)
        | SettingsCmd::Theme(_)
        | SettingsCmd::ThemeColour(_)
        | SettingsCmd::Corners(_)
        | SettingsCmd::Density(_)
        | SettingsCmd::ThemeReset => true,
        SettingsCmd::NewTab(cmd) => match cmd {
            NewTabCmd::Background(_)
            | NewTabCmd::Colour(_)
            | NewTabCmd::Wallpaper(_)
            | NewTabCmd::BehindTabs(_)
            | NewTabCmd::Show(..)
            | NewTabCmd::Rows(_)
            | NewTabCmd::Pick => true,
            NewTabCmd::RemovePicture
            | NewTabCmd::Add { .. }
            | NewTabCmd::Edit { .. }
            | NewTabCmd::Move { .. }
            | NewTabCmd::Delete(_)
            | NewTabCmd::Reset => false,
        },
        SettingsCmd::Engine(_)
        | SettingsCmd::CustomEngine(_)
        | SettingsCmd::CustomEngineRemove
        | SettingsCmd::Startup(_)
        | SettingsCmd::Autofill(_)
        | SettingsCmd::SavePasswords(_)
        | SettingsCmd::Folder(_)
        | SettingsCmd::Tracking(_)
        | SettingsCmd::Home(_)
        | SettingsCmd::HttpsOnly(_)
        | SettingsCmd::StripParams(_)
        | SettingsCmd::Gpc(_)
        | SettingsCmd::WebRtc(_)
        | SettingsCmd::ExitClear(_)
        | SettingsCmd::ExitHistory(_)
        | SettingsCmd::ExitCookies(_)
        | SettingsCmd::ExitCache(_)
        | SettingsCmd::BookmarksBar(_)
        | SettingsCmd::Language(_)
        | SettingsCmd::Updates(_)
        | SettingsCmd::SleepTabs(_)
        | SettingsCmd::CtrlTabRecent(_)
        | SettingsCmd::Zoom(_)
        | SettingsCmd::ConfirmClose(_)
        | SettingsCmd::AskDownload(_)
        | SettingsCmd::VerticalTabs(_)
        | SettingsCmd::Ready
        | SettingsCmd::Section(_)
        | SettingsCmd::ClearData(_)
        | SettingsCmd::DeletePasswords
        | SettingsCmd::Shown
        | SettingsCmd::SignIn(_)
        | SettingsCmd::DefaultBrowser
        | SettingsCmd::SiteReset(_)
        | SettingsCmd::SiteClear(_)
        | SettingsCmd::Container(_)
        | SettingsCmd::Key(_)
        | SettingsCmd::Toolbar(_) => false,
    }
}

/// Whether the current window has the panel up.
pub(crate) fn up(app: &App) -> bool {
    app.win().overlay.mode == Mode::Customize
}

/// The new tab page the panel is beside: the active tab, when it shows one.
pub(crate) fn target(app: &App) -> Option<TabId> {
    let tabs = &app.win().tabs;
    tabs.active().filter(|&id| tabs.get(id).is_some_and(crate::newtab::shows_new_tab))
}

pub fn on_command(app: &mut App, cmd: CustomizeCmd) {
    match cmd {
        CustomizeCmd::Toggle if up(app) => overlay::close(app),
        CustomizeCmd::Toggle => {
            if target(app).is_some() {
                open(app, Opener::Customize);
            }
        }
        // (A message still on its way when the panel closed changes nothing.)
        CustomizeCmd::AllSettings | CustomizeCmd::Set(_) if !up(app) => {}
        CustomizeCmd::AllSettings => settings::open(app, Some(Section::Appearance)),
        CustomizeCmd::Set(cmd) => {
            if let Some(tab) = target(app) {
                settings::run(app, tab, cmd);
            }
        }
    }
}

/// The main menu's "Customize": a new tab page first, if the active tab is
/// none. The menu is closed already.
pub(crate) fn open_from_menu(app: &mut App) {
    // (Not `new_blank_tab`: the keyboard goes to the panel, and the address
    // box's `focus()` may arrive after it.)
    if target(app).is_none() && app.open_tab(url::BLANK, Placement::End, true).is_err() {
        return;
    }
    open(app, Opener::Menu);
}

/// Shows the panel and gives it the keyboard; Esc gives it back to `opener`.
fn open(app: &mut App, opener: Opener) {
    overlay::hand_over_from_strip(app, Some(opener));
    let Some(js) = script(app, "") else { return };
    let at = bounds(app);
    overlay::show(app, Mode::Customize, js, at.rect());
}

/// Where the panel goes (logical px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Area {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Area {
    /// The right edge of a window `size`, from `top` to the bottom, leaving
    /// the tab column (`side` wide) its place.
    fn of(size: LogicalSize<f64>, side: f64, top: f64) -> Self {
        let w = WIDTH.min((size.width - side).max(1.0));
        let y = top.min((size.height - 1.0).max(0.0));
        Self { x: (size.width - w).max(0.0), y, w, h: (size.height - y).max(1.0) }
    }

    pub(crate) fn rect(self) -> wry::Rect {
        overlay::rect(self.x, self.y, self.w, self.h)
    }
}

fn bounds(app: &App) -> Area {
    let top = if app.win().fullscreen.on() { 0.0 } else { app.top_rows().height() };
    Area::of(overlay::win_size(app), app.side(), top)
}

/// Called once the current window has taken in what happened: the panel stays
/// up only beside a new tab page (a tab switch and an address typed close it
/// at once; this catches a link followed on the page), and follows the
/// window's size, its rows and the tab column.
pub(crate) fn keep(app: &mut App) {
    if !up(app) {
        return;
    }
    if target(app).is_none() {
        return overlay::dismiss(app);
    }
    let at = bounds(app);
    overlay::follow(app, at);
}

/// What the panel is told.
#[derive(Serialize)]
struct View<'a> {
    #[serde(flatten)]
    look: settings::LookView<'a>,
    /// A short code for the page to word (never text from here).
    status: &'a str,
}

fn script(app: &App, status: &str) -> Option<String> {
    let view = View { look: settings::look_view(&app.settings).without_shortcuts(), status };
    let json = serde_json::to_string(&view).ok()?;
    Some(format!("xbCustomize.show({json})"))
}

/// Draws the current window's panel, if it is up, from the settings as they
/// are now.
pub(crate) fn redraw(app: &App) {
    if up(app)
        && let Some(view) = app.win().overlay.view()
        && let Some(js) = script(app, "")
    {
        let _ = view.evaluate_script(&js);
    }
}

/// Draws the panel again in every window that has it up: something it shows
/// may have changed. `status` is told to the one beside tab `from`.
pub(crate) fn render(app: &App, from: TabId, status: &str) {
    for (_, win) in app.wins.iter() {
        if win.overlay.mode == Mode::Customize
            && let Some(view) = win.overlay.view()
            && let Some(js) = script(app, if win.tabs.active() == Some(from) { status } else { "" })
        {
            let _ = view.evaluate_script(&js);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::UiCommand;

    fn set(message: &str) -> Option<UiCommand> {
        UiCommand::parse(&format!("cz-set:{message}"))
    }

    #[test]
    fn the_panel_is_not_told_the_shortcuts() {
        let state = settings::State::default();
        let told = |look| serde_json::to_string(&look).expect("strings and numbers");
        let page = told(settings::look_view(&state));
        assert!(page.contains("\"shortcuts\"") && page.contains("\"max_shortcuts\""), "{page}");
        let panel = told(settings::look_view(&state).without_shortcuts());
        assert!(!panel.contains("shortcuts") && panel.contains("\"rows\""), "{panel}");
    }

    #[test]
    fn the_panel_asks_for_the_looks_choices() {
        for message in [
            "st-appearance:dark",
            "st-theme:blue",
            "st-theme:background",
            "st-themecolor:#336699",
            "st-corners:round",
            "st-density:compact",
            "st-themereset",
            "st-ntbg:theme",
            "st-ntbg:picture",
            "st-ntcolor:#102030",
            "st-ntwall:aurora",
            "st-ntbehind:0",
            "st-ntshow:clock:0",
            "st-ntrows:3",
            "st-ntpick",
        ] {
            let cmd = SettingsCmd::parse_message(message).expect("a settings message");
            assert_eq!(set(message), Some(UiCommand::Customize(CustomizeCmd::Set(cmd))), "{message}");
        }
    }

    #[test]
    fn and_for_nothing_else_of_the_settings() {
        for message in [
            "st-engine:google",
            "st-home:https://example.com",
            "st-folder:C:\\x",
            "st-clear:all",
            "st-delpasswords",
            "st-default",
            "st-signin:1",
            "st-vertical:1",
            "st-bmbar:always",
            "st-tracking:off",
            "st-https:0",
            "st-webrtc:hide-local",
            "st-language:en",
            "st-ready",
            "st-section:privacy",
            "st-keyresetall",
            "st-ntnopic",
            "st-ntreset",
            "st-ntdel:0",
            "st-ntadd:a\nhttps://example.com",
            "st-tbreset",
        ] {
            assert!(SettingsCmd::parse_message(message).is_some(), "{message} is a settings message");
            assert_eq!(set(message), None, "{message}");
        }
    }

    #[test]
    fn what_is_malformed_or_unknown_is_no_command() {
        for body in [
            "cz-set",
            "cz-set:",
            "cz-set:st-theme",
            "cz-set:st-theme:plaid",
            "cz-set:st-ntwall:../secret",
            "cz-set:cz-set:st-themereset",
            "cz-set:ov-clear-data",
            "cz-toggle:1",
            "cz-settings:privacy",
            "cz-open",
        ] {
            assert_eq!(UiCommand::parse(body), None, "{body}");
        }
        // A bare settings message stays the settings page's alone.
        assert_eq!(UiCommand::parse("st-theme:blue"), None);
        assert_eq!(UiCommand::parse("cz-toggle"), Some(UiCommand::Customize(CustomizeCmd::Toggle)));
        assert_eq!(UiCommand::parse("cz-settings"), Some(UiCommand::Customize(CustomizeCmd::AllSettings)));
    }

    #[test]
    fn it_is_docked_at_the_right_under_the_rows() {
        let area = |w, h, side, top| Area::of(LogicalSize::new(w, h), side, top);
        assert_eq!(area(1200.0, 800.0, 0.0, 78.0), Area { x: 860.0, y: 78.0, w: WIDTH, h: 722.0 });
        // Vertical tabs: the column is left alone.
        assert_eq!(area(570.0, 240.0, 250.0, 38.0), Area { x: 250.0, y: 38.0, w: 320.0, h: 202.0 });
        // Nothing negative, however small the window.
        for size in [(0.0, 0.0), (100.0, 10.0), (340.0, 40.0)] {
            let at = area(size.0, size.1, 160.0, 78.0);
            assert!(at.x >= 0.0 && at.y >= 0.0 && at.w >= 1.0 && at.h >= 1.0, "{size:?}: {at:?}");
        }
    }
}
