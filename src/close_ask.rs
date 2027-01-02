//! The question before tabs are lost (the setting "Ask before closing several
//! tabs"): a window closed while others stay, a tab group closed, a workspace
//! deleted, other tabs
//! or those to the right closed from a tab's menu, or the program quit by the
//! user or to install an update. It is asked only when at least two tabs would not
//! come back by themselves at the next start: every tab of a window closed
//! among others, every private tab, and every other tab too when the next
//! start does not open the last session.
//!
//! The question is an overlay page of its window (`xbo.closeAsk`), answered
//! with `CloseAskCmd` only; whatever takes it off the screen answers "no". A
//! window must stay closable: with no overlay the close goes ahead, and so
//! does the same close asked again while the question's page has drawn nothing
//! for `DRAW_TIME`. Windows signing out or shutting down is not a close and is
//! never asked about (tao ends the loop without a `CloseRequested`). The
//! program's own reasons to close (a window's last tab closed, a webview that
//! failed) do not come here.

use crate::app::App;
use crate::overlay::{self, Mode};
use crate::settings::Startup;
use crate::tabs::{GroupId, SpaceId, TabId};
use crate::win::Win;
use std::time::{Duration, Instant};

/// How long a question's page has to say it is on screen before the same close
/// asked again goes ahead without it.
const DRAW_TIME: Duration = Duration::from_secs(3);

/// What is about to close.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closing {
    /// The current window.
    Window,
    /// The whole program, asked for by the user.
    Quit,
    /// The whole program, to install the update held ready.
    Update,
    /// A tab group of the current window ("Close group").
    Group(GroupId),
    /// A workspace of the current window ("Delete this workspace").
    Space(SpaceId),
    /// The tabs `ids` of the current window, beside tab `anchor` ("Close other
    /// tabs", "Close tabs to the right"): those the question counted, so a tab
    /// opened while it is up stays open.
    Tabs { anchor: TabId, ids: Vec<TabId> },
}

/// Messages of the question's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAskCmd {
    /// The question is on screen.
    Shown,
    /// "Close" (or "Quit", "Update").
    Close,
    /// The same with "Don't ask again" ticked.
    CloseNever,
    Cancel,
}

impl CloseAskCmd {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "ask-shown" => Some(Self::Shown),
            "ask-close" => Some(Self::Close),
            "ask-close-never" => Some(Self::CloseNever),
            "ask-cancel" => Some(Self::Cancel),
            _ => None,
        }
    }
}

/// The question up in a window (`Win::close_ask`).
#[derive(Debug, Clone)]
pub struct Ask {
    closing: Closing,
    /// When it was asked for, and the page has not said it drew it since.
    since: Instant,
    shown: bool,
}

/// A window about to close, as the question counts it.
#[derive(Debug, Clone, Copy)]
struct Open {
    tabs: usize,
    private: bool,
}

/// The tabs that would not come back by themselves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct AtStake {
    tabs: usize,
    private: bool,
}

/// What closing the windows `closing` loses. `ends`: the program ends with
/// them, so a normal window's tabs come back if the next start `restores` the
/// session.
fn at_stake(closing: impl IntoIterator<Item = Open>, ends: bool, restores: bool) -> AtStake {
    closing
        .into_iter()
        .filter(|w| !ends || w.private || !restores)
        .fold(AtStake::default(), |a, w| AtStake { tabs: a.tabs + w.tabs, private: a.private || w.private })
}

fn lost_by(app: &App, closing: &Closing) -> AtStake {
    let s = &app.settings.value;
    let restores = s.startup == Startup::Last && !crate::exit_clear::forgets_tabs(s);
    let open = |w: &Win| Open { tabs: w.tabs.ids().count(), private: w.private };
    match closing {
        // Closed tabs do not come back by themselves, whatever the setting.
        Closing::Group(group) => {
            let w = app.win();
            let tabs = w.tabs.group_members(*group).len();
            at_stake([Open { tabs, private: w.private }], false, restores)
        }
        Closing::Space(space) => {
            let w = app.win();
            let tabs = w.tabs.space_tabs(*space).len();
            at_stake([Open { tabs, private: w.private }], false, restores)
        }
        Closing::Tabs { ids, .. } => at_stake([Open { tabs: ids.len(), private: app.win().private }], false, restores),
        Closing::Window if app.wins.len() > 1 => at_stake([open(app.win())], false, restores),
        // The last window's closing ends the program, as quitting does.
        Closing::Window | Closing::Quit | Closing::Update => {
            at_stake(app.wins.iter().map(|(_, w)| open(w)), true, restores)
        }
    }
}

/// Closes `closing`, asking first if tabs would be lost.
pub fn request(app: &mut App, closing: Closing) {
    let lost = lost_by(app, &closing);
    if !app.settings.value.confirm_close || lost.tabs < 2 {
        return proceed(app, closing);
    }
    let now = Instant::now();
    // Asked again for the same: a page that never drew the question must not
    // keep the window open.
    let undrawn = app.win().close_ask.as_ref().filter(|a| a.closing == closing && !a.shown).map(|a| a.since);
    if undrawn.is_some_and(|since| now.duration_since(since) >= DRAW_TIME) {
        overlay::close(app);
        return proceed(app, closing);
    }
    let since = undrawn.unwrap_or(now);
    // A window that is minimized or behind others can be closed too (the
    // taskbar's "Close window"): it comes forward, or nobody sees the question.
    if app.win().window.is_minimized() {
        app.win().window.set_minimized(false);
    }
    if !app.in_front() {
        app.bring_to_front();
    }
    let kind = match closing {
        Closing::Window => "window",
        Closing::Quit => "quit",
        Closing::Update => "update",
        Closing::Group(_) => "group",
        Closing::Space(_) => "space",
        Closing::Tabs { .. } => "tabs",
    };
    let view = serde_json::json!({ "kind": kind, "tabs": lost.tabs, "private": lost.private });
    // Whatever is up makes way (and is answered "no" if it asks something).
    overlay::hand_over(app);
    app.win_mut().close_ask = Some(Ask { closing: closing.clone(), since, shown: false });
    overlay::show_close_ask(app, format!("xbo.closeAsk({view})"));
    if app.win().overlay.mode != Mode::CloseAsk {
        // No overlay, no question.
        app.win_mut().close_ask = None;
        proceed(app, closing);
    }
}

fn proceed(app: &mut App, closing: Closing) {
    match closing {
        Closing::Window => app.close_window(app.win_id()),
        Closing::Quit => app.quit = true,
        Closing::Update => crate::update::page::start_held(app),
        Closing::Group(group) => crate::tab_groups::close_group(app, group),
        Closing::Space(space) => crate::workspaces::delete(app, space),
        Closing::Tabs { anchor, ids } => crate::strip::close_beside(app, anchor, &ids),
    }
}

/// An answer from the overlay page of the current window (`ui` takes it from
/// no other webview).
pub fn on_command(app: &mut App, cmd: CloseAskCmd) {
    // An answer to a question that is not shown is no answer.
    let Some(ask) = app.win().close_ask.clone().filter(|_| app.win().overlay.mode == Mode::CloseAsk) else { return };
    match cmd {
        CloseAskCmd::Shown => app.win_mut().close_ask = Some(Ask { shown: true, ..ask }),
        CloseAskCmd::Cancel => {
            overlay::close(app);
            app.focus_after_switch();
        }
        CloseAskCmd::Close | CloseAskCmd::CloseNever => {
            if cmd == CloseAskCmd::CloseNever {
                crate::settings::stop_asking_before_close(app);
            }
            overlay::close(app);
            app.focus_after_switch();
            proceed(app, ask.closing);
        }
    }
}

/// The overlay stopped showing the question, whatever the reason: "no".
pub fn on_question_closed(app: &mut App) {
    app.win_mut().close_ask = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn normal(tabs: usize) -> Open {
        Open { tabs, private: false }
    }

    fn private(tabs: usize) -> Open {
        Open { tabs, private: true }
    }

    fn lost(tabs: usize, private: bool) -> AtStake {
        AtStake { tabs, private }
    }

    #[test]
    fn a_window_closed_among_others_loses_its_tabs() {
        for restores in [false, true] {
            assert_eq!(at_stake([normal(3)], false, restores), lost(3, false));
            assert_eq!(at_stake([private(2)], false, restores), lost(2, true));
        }
    }

    #[test]
    fn quitting_loses_only_what_the_next_start_does_not_open() {
        let all = [normal(3), private(2), normal(1)];
        assert_eq!(at_stake(all, true, true), lost(2, true));
        assert_eq!(at_stake(all, true, false), lost(6, true));
        assert_eq!(at_stake([normal(5)], true, true), lost(0, false));
        assert_eq!(at_stake([normal(5)], true, false), lost(5, false));
    }

    #[test]
    fn answers_are_a_closed_set() {
        assert_eq!(CloseAskCmd::parse("ask-shown"), Some(CloseAskCmd::Shown));
        assert_eq!(CloseAskCmd::parse("ask-close"), Some(CloseAskCmd::Close));
        assert_eq!(CloseAskCmd::parse("ask-close-never"), Some(CloseAskCmd::CloseNever));
        assert_eq!(CloseAskCmd::parse("ask-cancel"), Some(CloseAskCmd::Cancel));
        for no in ["ask", "ask-", "ask-close-always", "ASK-CLOSE", ""] {
            assert_eq!(CloseAskCmd::parse(no), None, "{no}");
        }
    }
}
