//! "Keyboard shortcuts" in the settings tab: what its page asks, the key press
//! being waited for, and what the page is told (`keymap` holds the rules).
//!
//! The page names an action and nothing else. Keys are read by the native key
//! handler (`native::attach_accelerators`), never taken from the page.

use serde::Serialize;

use crate::app::App;
use crate::commands::Mods;
use crate::keymap::{self, Action, Chord, Holder, Keymap, Refusal};
use crate::settings::{self, Section};
use crate::tabs::TabId;
use crate::win::Origin;

/// What the settings page asks about shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCmd {
    /// Wait for new keys for an action.
    Change(Action),
    TurnOff(Action),
    Reset(Action),
    ResetAll,
    /// Give the keys to the waiting action although another has them.
    Take,
    Cancel,
    /// While waiting, the page was sent a key the browser does not report as a
    /// shortcut: a key alone (`Refusal::NeedsModifier`) or Tab.
    Plain(Refusal),
}

impl KeyCmd {
    pub const NAMES: [&str; 7] =
        ["st-keychange", "st-keyoff", "st-keyreset", "st-keyresetall", "st-keytake", "st-keycancel", "st-keyplain"];

    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        match (name, arg) {
            ("st-keychange", Some(id)) => Action::from_id(id).map(Self::Change),
            ("st-keyoff", Some(id)) => Action::from_id(id).map(Self::TurnOff),
            ("st-keyreset", Some(id)) => Action::from_id(id).map(Self::Reset),
            ("st-keyresetall", None) => Some(Self::ResetAll),
            ("st-keytake", None) => Some(Self::Take),
            ("st-keycancel", None) => Some(Self::Cancel),
            ("st-keyplain", Some("tab")) => Some(Self::Plain(Refusal::Tab)),
            ("st-keyplain", Some("other")) => Some(Self::Plain(Refusal::NeedsModifier)),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
enum Edit {
    #[default]
    Idle,
    /// The next keys pressed in `tab` are `action`'s.
    Waiting { tab: TabId, action: Action, refused: Option<Refusal> },
    /// `holder` has `chord`; the user decides.
    Conflict { tab: TabId, action: Action, chord: Chord, holder: Holder },
}

/// What was done, to be announced once.
#[derive(Debug)]
enum Said {
    Set(Action, Chord),
    Off(Action),
    /// With the other actions that went back to their defaults.
    Reset(Action, Vec<Action>),
    ResetAll,
    Refused(Action, Refusal),
}

/// Where a change of keys has got to.
#[derive(Debug, Default)]
pub struct KeyEdit {
    edit: Edit,
    said: Option<(TabId, Said)>,
    /// Counts what was said, so that the page announces each thing once.
    serial: u32,
}

impl KeyEdit {
    fn say(&mut self, tab: TabId, said: Said) {
        self.serial = self.serial.wrapping_add(1);
        self.said = Some((tab, said));
    }

    /// Stops waiting for keys or for an answer.
    pub fn cancel(&mut self) {
        self.edit = Edit::Idle;
        keymap::set_capture(None);
    }

    /// The page of `tab` is new: nothing said before is for it.
    pub fn forget(&mut self, tab: TabId) {
        self.cancel();
        if self.said.as_ref().is_some_and(|(t, _)| *t == tab) {
            self.said = None;
        }
    }

    /// What the page of `tab` is told.
    pub fn view(&self, map: &Keymap, tab: TabId) -> View {
        let rows = Action::ALL
            .into_iter()
            .map(|a| Row {
                id: a.id(),
                name: a.name(),
                keys: map.keys(a).into_iter().map(Chord::label).collect(),
                changed: map.changed(a),
            })
            .collect();
        let edit = match self.edit {
            Edit::Waiting { tab: t, action, refused } if t == tab => Some(Editing {
                id: action.id(),
                name: action.name(),
                why: refused.map_or("", Refusal::code),
                keys: String::new(),
                holder: String::new(),
            }),
            Edit::Conflict { tab: t, action, chord, holder } if t == tab => Some(Editing {
                id: action.id(),
                name: action.name(),
                why: "conflict",
                keys: chord.label(),
                holder: holder.name(),
            }),
            Edit::Idle | Edit::Waiting { .. } | Edit::Conflict { .. } => None,
        };
        let said = self.said.as_ref().filter(|(t, _)| *t == tab).map(|(_, said)| {
            let (code, action, keys, also) = match said {
                Said::Set(a, chord) => ("set", Some(*a), chord.label(), &[][..]),
                Said::Off(a) => ("off", Some(*a), String::new(), &[][..]),
                Said::Reset(a, also) => ("reset", Some(*a), String::new(), &also[..]),
                Said::ResetAll => ("reset-all", None, String::new(), &[][..]),
                Said::Refused(a, why) => (why.code(), Some(*a), String::new(), &[][..]),
            };
            SaidView {
                n: self.serial,
                code,
                name: action.map(Action::name).unwrap_or_default(),
                keys,
                also: also.iter().map(|a| a.name()).collect::<Vec<_>>().join(", "),
            }
        });
        View { rows, changed: !map.is_default(), edit, said }
    }
}

#[derive(Serialize)]
pub struct View {
    rows: Vec<Row>,
    /// Whether anything differs from the defaults.
    changed: bool,
    edit: Option<Editing>,
    said: Option<SaidView>,
}

#[derive(Serialize)]
struct Row {
    id: &'static str,
    name: String,
    /// Empty when the action has no keys.
    keys: Vec<String>,
    changed: bool,
}

/// The row being changed.
#[derive(Serialize)]
struct Editing {
    id: &'static str,
    name: String,
    /// Empty, "conflict", or why the last keys were refused.
    why: &'static str,
    /// In a conflict, the keys and who has them.
    keys: String,
    holder: String,
}

#[derive(Serialize)]
struct SaidView {
    n: u32,
    code: &'static str,
    name: String,
    keys: String,
    also: String,
}

/// A shortcut command of settings tab `tab`'s page.
pub fn on_command(app: &mut App, tab: TabId, cmd: KeyCmd) {
    let mut map = app.settings.value.shortcuts.clone();
    let state = &mut app.settings.key_edit;
    match cmd {
        KeyCmd::Change(action) => {
            state.said = None;
            state.edit = Edit::Waiting { tab, action, refused: None };
            keymap::set_capture(Some(Origin::Tab(tab)));
        }
        KeyCmd::Cancel => state.cancel(),
        KeyCmd::Plain(why) => {
            if let Edit::Waiting { tab: t, refused, .. } = &mut state.edit
                && *t == tab
            {
                *refused = Some(why);
            }
        }
        KeyCmd::TurnOff(action) => {
            state.cancel();
            match map.turn_off(action) {
                Ok(()) => state.say(tab, Said::Off(action)),
                Err(why) => state.say(tab, Said::Refused(action, why)),
            }
        }
        KeyCmd::Reset(action) => {
            state.cancel();
            let also = map.reset(action);
            state.say(tab, Said::Reset(action, also));
        }
        KeyCmd::ResetAll => {
            state.cancel();
            map.reset_all();
            state.say(tab, Said::ResetAll);
        }
        KeyCmd::Take => {
            if let Edit::Conflict { tab: t, action, chord, .. } = state.edit
                && t == tab
            {
                state.cancel();
                match map.assign(action, chord) {
                    Ok(()) => state.say(tab, Said::Set(action, chord)),
                    Err(why) => state.say(tab, Said::Refused(action, why)),
                }
            }
        }
    }
    apply(app, map);
    settings::render_all(app, tab, "");
}

/// Keys pressed in a view that is waiting for a new shortcut.
pub fn on_captured(app: &mut App, origin: Origin, chord: Chord) {
    let Origin::Tab(tab) = origin else { return };
    let mut map = app.settings.value.shortcuts.clone();
    let state = &mut app.settings.key_edit;
    let Edit::Waiting { tab: t, action, .. } = state.edit else { return };
    if t != tab {
        return;
    }
    if chord == (Chord { vk: crate::page_tools::keys::ESCAPE, mods: Mods::default() }) {
        state.cancel();
    } else if let Some(why) = map.refusal(action, chord) {
        state.edit = Edit::Waiting { tab, action, refused: Some(why) };
    } else if let Some(holder) = map.holder(action, chord) {
        // The answer is given with the keys: they are keys again.
        state.cancel();
        state.edit = Edit::Conflict { tab, action, chord, holder };
    } else {
        state.cancel();
        match map.assign(action, chord) {
            Ok(()) => state.say(tab, Said::Set(action, chord)),
            Err(why) => state.say(tab, Said::Refused(action, why)),
        }
    }
    apply(app, map);
    settings::render_all(app, tab, "");
}

/// Stops waiting for keys once the tab that was asked is not the one in front
/// of a window, at its shortcuts: keys elsewhere must not be swallowed.
pub fn check(app: &mut App) {
    let tab = match app.settings.key_edit.edit {
        Edit::Idle => return,
        Edit::Waiting { tab, .. } | Edit::Conflict { tab, .. } => tab,
    };
    let in_front = app.wins.iter().any(|(_, w)| {
        w.tabs.active() == Some(tab) && w.tabs.get(tab).and_then(|t| t.settings_section()) == Some(Section::Shortcuts)
    });
    if !in_front {
        app.settings.key_edit.cancel();
        settings::render_all(app, tab, "");
    }
}

/// Keeps `map` if it differs from the one in use, and has every window show
/// its keys.
fn apply(app: &mut App, map: Keymap) {
    if app.settings.set_shortcuts(map) {
        app.each_window(App::mark_dirty);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_names_actions_and_never_keys() {
        for name in KeyCmd::NAMES {
            assert_eq!(KeyCmd::parse(name, Some("ctrl+84")), None, "{name}");
            assert_eq!(KeyCmd::parse(name, Some("")), None, "{name}");
        }
        assert_eq!(KeyCmd::parse("st-keychange", Some("new-tab")), Some(KeyCmd::Change(Action::NewTab)));
        assert_eq!(KeyCmd::parse("st-keyoff", Some("menu")), Some(KeyCmd::TurnOff(Action::Menu)));
        assert_eq!(KeyCmd::parse("st-keyreset", Some("tab-1")), Some(KeyCmd::Reset(Action::Tab1)));
        assert_eq!(KeyCmd::parse("st-keyresetall", None), Some(KeyCmd::ResetAll));
        assert_eq!(KeyCmd::parse("st-keytake", None), Some(KeyCmd::Take));
        assert_eq!(KeyCmd::parse("st-keycancel", None), Some(KeyCmd::Cancel));
        assert_eq!(KeyCmd::parse("st-keyplain", Some("tab")), Some(KeyCmd::Plain(Refusal::Tab)));
        assert_eq!(KeyCmd::parse("st-keyplain", Some("other")), Some(KeyCmd::Plain(Refusal::NeedsModifier)));
        for name in ["st-keychange", "st-keyoff", "st-keyreset", "st-keyplain"] {
            assert_eq!(KeyCmd::parse(name, None), None, "{name}");
        }
        assert_eq!(KeyCmd::parse("st-keyresetall", Some("new-tab")), None);
    }

    #[test]
    fn a_page_is_told_only_what_is_its_own() {
        let mut state = KeyEdit::default();
        let mut ids = crate::tabs::TabIds::default();
        let (mine, other) = (ids.next(), ids.next());
        state.say(mine, Said::ResetAll);
        state.edit = Edit::Waiting { tab: mine, action: Action::NewTab, refused: Some(Refusal::Tab) };
        let map = Keymap::default();
        let view = state.view(&map, mine);
        assert_eq!(view.rows.len(), Action::ALL.len());
        assert!(!view.changed);
        assert_eq!(view.edit.map(|e| (e.id, e.why)), Some(("new-tab", "tab")));
        assert_eq!(view.said.map(|s| (s.n, s.code)), Some((1, "reset-all")));
        let view = state.view(&map, other);
        assert!(view.edit.is_none() && view.said.is_none());
        state.forget(mine);
        let view = state.view(&map, mine);
        assert!(view.edit.is_none() && view.said.is_none());
    }
}
