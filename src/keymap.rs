//! The keyboard shortcuts in use: the default keys of every action, the
//! user's own keys over them, what may be bound, and how a chord is written in
//! `settings.json` and shown in the interface.
//!
//! `Shortcut` stays the closed set of things a key can do. This module only
//! changes which chord leads to which of them.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::bookmarks::BookmarkKey;
use crate::commands::{Mods, Shortcut, vk};
use crate::i18n;
use crate::page_tools::PageKey;
use crate::strip::TabKey;
use crate::win::Origin;

/// Longest chord `settings.json` may name ("ctrl+shift+alt+255" is 18).
const MAX_CHORD: usize = 24;

const BACKSPACE: u32 = 0x08;
const ENTER: u32 = 0x0D;
const SPACE: u32 = 0x20;
const END: u32 = 0x23;
const HOME: u32 = 0x24;
const UP: u32 = 0x26;
const DOWN: u32 = 0x28;
const INSERT: u32 = 0x2D;
const F1: u32 = 0x70;
const F4: u32 = 0x73;
const F10: u32 = 0x79;
const F11: u32 = 0x7A;
const F12: u32 = 0x7B;
const NUMPAD0: u32 = 0x60;
const NUMPAD9: u32 = 0x69;
const OEM_PLUS: u32 = 0xBB;
const OEM_MINUS: u32 = 0xBD;
const ADD: u32 = 0x6B;
const SUBTRACT: u32 = 0x6D;
const B: u32 = 0x42;
const O: u32 = 0x4F;
const P: u32 = 0x50;

/// A key with the modifiers held for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    /// Windows virtual-key code.
    pub vk: u32,
    pub mods: Mods,
}

const fn chord(ctrl: bool, shift: bool, alt: bool, vk: u32) -> Chord {
    Chord { vk, mods: Mods { ctrl, shift, alt } }
}
const fn key(vk: u32) -> Chord {
    chord(false, false, false, vk)
}
const fn shift(vk: u32) -> Chord {
    chord(false, true, false, vk)
}
const fn ctrl(vk: u32) -> Chord {
    chord(true, false, false, vk)
}
const fn ctrl_shift(vk: u32) -> Chord {
    chord(true, true, false, vk)
}
const fn alt(vk: u32) -> Chord {
    chord(false, false, true, vk)
}

/// Why keys cannot be given to an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A key alone, or with Shift only, types or moves about.
    NeedsModifier,
    /// Text boxes need them, or AltGr types with them.
    Typing,
    /// Tab moves between controls.
    Tab,
    /// Esc stops and cancels things.
    Esc,
    /// The address bar and the lists open in a new tab with it.
    Enter,
    /// Windows acts on them.
    Windows,
    /// Not a key that can be bound.
    Unusable,
    /// The main menu, and settings with it, would be left without a key.
    Menu,
}

impl Refusal {
    /// The word the settings page knows it by.
    pub fn code(self) -> &'static str {
        match self {
            Self::NeedsModifier => "modifier",
            Self::Typing => "typing",
            Self::Tab => "tab",
            Self::Esc => "esc",
            Self::Enter => "enter",
            Self::Windows => "windows",
            Self::Unusable => "unusable",
            Self::Menu => "menu",
        }
    }
}

impl Chord {
    /// Whether these keys may be chosen for an action.
    fn check(self) -> Result<(), Refusal> {
        let Mods { ctrl, shift, alt } = self.mods;
        let vk = self.vk;
        // Ctrl+Alt is AltGr.
        if ctrl && alt {
            return Err(Refusal::Typing);
        }
        if vk == crate::page_tools::keys::ESCAPE {
            return Err(Refusal::Esc);
        }
        let bindable = matches!(
            vk,
            BACKSPACE
                | vk::TAB
                | ENTER
                | SPACE..=0x28
                | INSERT
                | vk::DELETE
                | 0x30..=0x39
                | 0x41..=0x5A
                | NUMPAD0..=0x6F
                | F1..=F12
                | 0xBA..=0xC0
                | 0xDB..=0xDF
                | 0xE2
        );
        if !bindable {
            return Err(Refusal::Unusable);
        }
        if vk == vk::TAB && !ctrl {
            return Err(Refusal::Tab);
        }
        if vk == ENTER && (ctrl || alt) {
            return Err(Refusal::Enter);
        }
        // Alt+F4 closes the window, Alt+Space opens its menu, Shift+F10 is the
        // keyboard's right click.
        if (alt && matches!(vk, F4 | SPACE)) || (shift && !ctrl && !alt && vk == F10) {
            return Err(Refusal::Windows);
        }
        if !ctrl && !alt && !(F1..=F12).contains(&vk) {
            return Err(Refusal::NeedsModifier);
        }
        // Select all, copy, cut, redo (with Shift these are free), paste and
        // undo (with Shift too), and moving or deleting by words.
        let edits = ctrl
            && match vk {
                0x41 | 0x43 | 0x58 | 0x59 | vk::DELETE => !shift,
                0x56 | 0x5A => true,
                BACKSPACE | INSERT | END | HOME | vk::LEFT | UP | vk::RIGHT | DOWN => true,
                _ => false,
            };
        // Alt with the number pad types a character by its code.
        if edits || (alt && (NUMPAD0..=NUMPAD9).contains(&vk)) {
            return Err(Refusal::Typing);
        }
        Ok(())
    }

    /// Whether `action` may have these keys: `check`, except that its own
    /// default keys are always its to take back.
    fn check_for(self, action: Action) -> Result<(), Refusal> {
        let spec = action.spec();
        if spec.main.contains(&self) || spec.also.contains(&self) { Ok(()) } else { self.check() }
    }

    /// As `settings.json` writes it: `ctrl+shift+84`.
    fn write(self) -> String {
        let Mods { ctrl, shift, alt } = self.mods;
        let mut out = String::new();
        for (on, word) in [(ctrl, "ctrl+"), (shift, "shift+"), (alt, "alt+")] {
            if on {
                out.push_str(word);
            }
        }
        out.push_str(&self.vk.to_string());
        out
    }

    /// `write` backwards, and nothing else.
    fn read(text: &str) -> Option<Self> {
        if text.len() > MAX_CHORD {
            return None;
        }
        let mut rest = text;
        let mut take = |word: &str| match rest.strip_prefix(word) {
            Some(after) => {
                rest = after;
                true
            }
            None => false,
        };
        let mods = Mods { ctrl: take("ctrl+"), shift: take("shift+"), alt: take("alt+") };
        let digits = !rest.is_empty() && !rest.starts_with('0') && rest.bytes().all(|b| b.is_ascii_digit());
        let vk = digits.then(|| rest.parse::<u8>().ok()).flatten()?;
        Some(Self { vk: u32::from(vk), mods })
    }

    /// As the interface shows it: `Ctrl+Shift+T`.
    pub fn label(self) -> String {
        let Mods { ctrl, shift, alt } = self.mods;
        let mut parts = Vec::new();
        for (on, word) in [(ctrl, "keys.ctrl"), (alt, "keys.alt"), (shift, "keys.shift")] {
            if on {
                parts.push(modifier_name(word));
            }
        }
        parts.push(key_name(self.vk));
        parts.join("+")
    }
}

fn modifier_name(word: &str) -> String {
    match word {
        "keys.ctrl" => i18n::t("keys.ctrl"),
        "keys.alt" => i18n::t("keys.alt"),
        _ => i18n::t("keys.shift"),
    }
    .to_string()
}

/// The name of the key `vk` as the keyboard prints it, in the interface's
/// language.
fn key_name(vk: u32) -> String {
    let named = match vk {
        BACKSPACE => i18n::t("keys.backspace"),
        vk::TAB => i18n::t("keys.tab"),
        ENTER => i18n::t("keys.enter"),
        SPACE => i18n::t("keys.space"),
        vk::PRIOR => i18n::t("keys.page-up"),
        vk::NEXT => i18n::t("keys.page-down"),
        END => i18n::t("keys.end"),
        HOME => i18n::t("keys.home"),
        vk::LEFT => i18n::t("keys.left"),
        UP => i18n::t("keys.up"),
        vk::RIGHT => i18n::t("keys.right"),
        DOWN => i18n::t("keys.down"),
        INSERT => i18n::t("keys.insert"),
        vk::DELETE => i18n::t("keys.delete"),
        vk::BROWSER_BACK => i18n::t("keys.browser-back"),
        vk::BROWSER_FORWARD => i18n::t("keys.browser-forward"),
        0x30..=0x39 | 0x41..=0x5A => return char::from(vk as u8).to_string(),
        F1..=F12 => return format!("F{}", vk - F1 + 1),
        NUMPAD0..=0x6F => {
            const PAD: [&str; 16] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "+", ",", "-", ".", "/"];
            let printed = PAD[(vk - NUMPAD0) as usize];
            return i18n::tf("keys.numpad", &[("key", printed)]);
        }
        OEM_PLUS => "+",
        0xBC => ",",
        OEM_MINUS => "-",
        0xBE => ".",
        _ => return printed_key(vk),
    };
    named.to_string()
}

/// A punctuation key, whose character depends on the keyboard layout.
fn printed_key(vk: u32) -> String {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_CHAR, MapVirtualKeyW};
        // SAFETY: MapVirtualKeyW takes two integers, touches no memory of
        // ours and answers 0 for a key it has no character for.
        let code = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) };
        // The top bit marks a dead key; the character is in the low half.
        if let Some(c) = char::from_u32(code & 0xFFFF).filter(|c| !c.is_control() && !c.is_whitespace()) {
            return match c {
                'i' if i18n::current() == i18n::Language::Turkish => "İ".to_string(),
                _ => c.to_uppercase().to_string(),
            };
        }
    }
    // No character to be had: the key of that code on a US keyboard.
    match vk {
        0xBA => ";",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC | 0xE2 => "\\",
        0xDD => "]",
        0xDE => "'",
        _ => "?",
    }
    .to_string()
}

/// One thing a shortcut does, as the settings page lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    NewTab,
    NewWindow,
    PrivateWindow,
    CloseTab,
    ReopenTab,
    Quit,
    Address,
    Search,
    Back,
    Forward,
    Reload,
    HardReload,
    NextTab,
    PrevTab,
    CycleTab,
    CycleTabBack,
    Tab1,
    Tab2,
    Tab3,
    Tab4,
    Tab5,
    Tab6,
    Tab7,
    Tab8,
    LastTab,
    MoveTabLeft,
    MoveTabRight,
    SplitView,
    OtherPane,
    NextSpace,
    PrevSpace,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Fullscreen,
    History,
    Bookmark,
    Bookmarks,
    BookmarksBar,
    Downloads,
    Menu,
    Reader,
    Pip,
    Screenshot,
    ClearData,
}

/// An action's name in `settings.json` and its default keys. `main` are the
/// ones the interface shows (the first in tooltips); `also` work too and are
/// shown only when `main` has all been given away.
struct Spec {
    id: &'static str,
    main: &'static [Chord],
    also: &'static [Chord],
}

macro_rules! spec {
    // An action Taser gives no keys: the user may.
    ($id:literal) => {{
        const SPEC: Spec = Spec { id: $id, main: &[], also: &[] };
        &SPEC
    }};
    ($id:literal, [$($main:expr),+]) => {
        spec!($id, [$($main),+], [])
    };
    ($id:literal, [$($main:expr),+], [$($also:expr),*]) => {{
        const SPEC: Spec = Spec { id: $id, main: &[$($main),+], also: &[$($also),*] };
        &SPEC
    }};
}

impl Action {
    /// In the order the settings page lists them.
    pub const ALL: [Self; 45] = [
        Self::NewTab,
        Self::NewWindow,
        Self::PrivateWindow,
        Self::CloseTab,
        Self::ReopenTab,
        Self::Quit,
        Self::Address,
        Self::Search,
        Self::Back,
        Self::Forward,
        Self::Reload,
        Self::HardReload,
        Self::NextTab,
        Self::PrevTab,
        Self::CycleTab,
        Self::CycleTabBack,
        Self::Tab1,
        Self::Tab2,
        Self::Tab3,
        Self::Tab4,
        Self::Tab5,
        Self::Tab6,
        Self::Tab7,
        Self::Tab8,
        Self::LastTab,
        Self::MoveTabLeft,
        Self::MoveTabRight,
        Self::SplitView,
        Self::OtherPane,
        Self::NextSpace,
        Self::PrevSpace,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ZoomReset,
        Self::Fullscreen,
        Self::History,
        Self::Bookmark,
        Self::Bookmarks,
        Self::BookmarksBar,
        Self::Downloads,
        Self::Menu,
        Self::Reader,
        Self::Pip,
        Self::Screenshot,
        Self::ClearData,
    ];

    fn spec(self) -> &'static Spec {
        match self {
            Self::NewTab => spec!("new-tab", [ctrl(vk::T)]),
            Self::NewWindow => spec!("new-window", [ctrl(vk::N)]),
            Self::PrivateWindow => spec!("private-window", [ctrl_shift(vk::N)]),
            Self::CloseTab => spec!("close-tab", [ctrl(vk::W)]),
            Self::ReopenTab => spec!("reopen-tab", [ctrl_shift(vk::T)]),
            Self::Quit => spec!("quit", [ctrl_shift(vk::Q)]),
            Self::Address => spec!("address", [ctrl(vk::L), alt(vk::D), key(vk::F6)]),
            Self::Search => spec!("search", [ctrl(vk::K), ctrl(vk::E)]),
            Self::Back => {
                spec!("back", [alt(vk::LEFT)], [key(vk::BROWSER_BACK), shift(vk::BROWSER_BACK)])
            }
            Self::Forward => {
                spec!("forward", [alt(vk::RIGHT)], [key(vk::BROWSER_FORWARD), shift(vk::BROWSER_FORWARD)])
            }
            Self::Reload => spec!("reload", [ctrl(vk::R), key(vk::F5)], [shift(vk::F5)]),
            Self::HardReload => {
                spec!("hard-reload", [ctrl_shift(vk::R), ctrl(vk::F5)], [ctrl_shift(vk::F5)])
            }
            Self::NextTab => spec!("next-tab", [ctrl(vk::NEXT)]),
            Self::PrevTab => spec!("prev-tab", [ctrl(vk::PRIOR)]),
            Self::CycleTab => spec!("cycle-tab", [ctrl(vk::TAB)]),
            Self::CycleTabBack => spec!("cycle-tab-back", [ctrl_shift(vk::TAB)]),
            Self::Tab1 => spec!("tab-1", [ctrl(0x31)], [ctrl(0x61)]),
            Self::Tab2 => spec!("tab-2", [ctrl(0x32)], [ctrl(0x62)]),
            Self::Tab3 => spec!("tab-3", [ctrl(0x33)], [ctrl(0x63)]),
            Self::Tab4 => spec!("tab-4", [ctrl(0x34)], [ctrl(0x64)]),
            Self::Tab5 => spec!("tab-5", [ctrl(0x35)], [ctrl(0x65)]),
            Self::Tab6 => spec!("tab-6", [ctrl(0x36)], [ctrl(0x66)]),
            Self::Tab7 => spec!("tab-7", [ctrl(0x37)], [ctrl(0x67)]),
            Self::Tab8 => spec!("tab-8", [ctrl(0x38)], [ctrl(0x68)]),
            Self::LastTab => spec!("last-tab", [ctrl(0x39)], [ctrl(NUMPAD9)]),
            Self::MoveTabLeft => spec!("move-tab-left", [ctrl_shift(vk::PRIOR)]),
            Self::MoveTabRight => spec!("move-tab-right", [ctrl_shift(vk::NEXT)]),
            Self::SplitView => spec!("split-view"),
            Self::OtherPane => spec!("other-pane"),
            Self::NextSpace => spec!("next-workspace"),
            Self::PrevSpace => spec!("previous-workspace"),
            Self::ZoomIn => {
                spec!("zoom-in", [ctrl(OEM_PLUS)], [ctrl_shift(OEM_PLUS), ctrl(ADD), ctrl_shift(ADD)])
            }
            Self::ZoomOut => {
                spec!("zoom-out", [ctrl(OEM_MINUS)], [ctrl_shift(OEM_MINUS), ctrl(SUBTRACT), ctrl_shift(SUBTRACT)])
            }
            Self::ZoomReset => spec!("zoom-reset", [ctrl(0x30)], [ctrl(NUMPAD0)]),
            Self::Fullscreen => spec!("fullscreen", [key(F11)]),
            Self::History => spec!("history", [ctrl(vk::H)]),
            Self::Bookmark => spec!("bookmark", [ctrl(vk::D)]),
            Self::Bookmarks => spec!("bookmarks", [ctrl_shift(O)]),
            Self::BookmarksBar => spec!("bookmarks-bar", [ctrl_shift(B)]),
            Self::Downloads => spec!("downloads", [ctrl(vk::J)]),
            Self::Menu => spec!("menu", [alt(vk::F), alt(vk::E)]),
            Self::Reader => spec!("reader", [ctrl_shift(vk::U)]),
            Self::Pip => spec!("pip", [ctrl_shift(vk::Y)]),
            Self::Screenshot => spec!("screenshot", [ctrl_shift(vk::S)]),
            Self::ClearData => spec!("clear-data", [ctrl_shift(vk::DELETE)]),
        }
    }

    pub fn id(self) -> &'static str {
        self.spec().id
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// What it is called.
    pub fn name(self) -> String {
        let numbered = |n: &str| i18n::tf("shortcuts.name.tab", &[("n", n)]);
        match self {
            Self::NewTab => i18n::t("menu.new-tab"),
            Self::NewWindow => i18n::t("menu.new-window"),
            Self::PrivateWindow => i18n::t("menu.new-private-window"),
            Self::CloseTab => i18n::t("strip.tab-close"),
            Self::ReopenTab => i18n::t("shortcuts.name.reopen-tab"),
            Self::Quit => i18n::t("menu.exit"),
            Self::Address => i18n::t("shortcuts.name.address"),
            Self::Search => i18n::t("shortcuts.name.search"),
            Self::Back => i18n::t("strip.back"),
            Self::Forward => i18n::t("strip.forward"),
            Self::Reload => i18n::t("strip.reload"),
            Self::HardReload => i18n::t("shortcuts.name.hard-reload"),
            Self::NextTab => i18n::t("shortcuts.name.next-tab"),
            Self::PrevTab => i18n::t("shortcuts.name.prev-tab"),
            Self::CycleTab => i18n::t("shortcuts.name.cycle-tab"),
            Self::CycleTabBack => i18n::t("shortcuts.name.cycle-tab-back"),
            Self::Tab1 => return numbered("1"),
            Self::Tab2 => return numbered("2"),
            Self::Tab3 => return numbered("3"),
            Self::Tab4 => return numbered("4"),
            Self::Tab5 => return numbered("5"),
            Self::Tab6 => return numbered("6"),
            Self::Tab7 => return numbered("7"),
            Self::Tab8 => return numbered("8"),
            Self::LastTab => i18n::t("shortcuts.name.last-tab"),
            Self::MoveTabLeft => i18n::t("shortcuts.name.move-tab-left"),
            Self::MoveTabRight => i18n::t("shortcuts.name.move-tab-right"),
            Self::SplitView => i18n::t("shortcuts.name.split-view"),
            Self::OtherPane => i18n::t("shortcuts.name.other-pane"),
            Self::NextSpace => i18n::t("shortcuts.name.next-workspace"),
            Self::PrevSpace => i18n::t("shortcuts.name.previous-workspace"),
            Self::ZoomIn => i18n::t("menu.zoom-in"),
            Self::ZoomOut => i18n::t("menu.zoom-out"),
            Self::ZoomReset => i18n::t("shortcuts.name.zoom-reset"),
            Self::Fullscreen => i18n::t("shortcuts.name.fullscreen"),
            Self::History => i18n::t("menu.history"),
            Self::Bookmark => i18n::t("shortcuts.name.bookmark"),
            Self::Bookmarks => i18n::t("menu.bookmarks"),
            Self::BookmarksBar => i18n::t("shortcuts.name.bookmarks-bar"),
            Self::Downloads => i18n::t("menu.downloads"),
            Self::Menu => i18n::t("menu.title"),
            Self::Reader => i18n::t("menu.reader"),
            Self::Pip => i18n::t("menu.pip"),
            Self::Screenshot => i18n::t("menu.screenshot"),
            Self::ClearData => i18n::t("shortcuts.name.clear-data"),
        }
        .to_string()
    }

    fn shortcut(self) -> Shortcut {
        match self {
            Self::NewTab => Shortcut::NewTab,
            Self::NewWindow => Shortcut::NewWindow,
            Self::PrivateWindow => Shortcut::PrivateWindow,
            Self::CloseTab => Shortcut::CloseTab,
            Self::ReopenTab => Shortcut::Tab(TabKey::Reopen),
            Self::Quit => Shortcut::Quit,
            Self::Address => Shortcut::FocusAddress,
            Self::Search => Shortcut::FocusSearch,
            Self::Back => Shortcut::Back,
            Self::Forward => Shortcut::Forward,
            Self::Reload => Shortcut::Reload,
            Self::HardReload => Shortcut::HardReload,
            Self::NextTab => Shortcut::NextTab,
            Self::PrevTab => Shortcut::PrevTab,
            Self::CycleTab => Shortcut::CtrlTab { reverse: false },
            Self::CycleTabBack => Shortcut::CtrlTab { reverse: true },
            Self::Tab1 => Shortcut::Tab(TabKey::Select(1)),
            Self::Tab2 => Shortcut::Tab(TabKey::Select(2)),
            Self::Tab3 => Shortcut::Tab(TabKey::Select(3)),
            Self::Tab4 => Shortcut::Tab(TabKey::Select(4)),
            Self::Tab5 => Shortcut::Tab(TabKey::Select(5)),
            Self::Tab6 => Shortcut::Tab(TabKey::Select(6)),
            Self::Tab7 => Shortcut::Tab(TabKey::Select(7)),
            Self::Tab8 => Shortcut::Tab(TabKey::Select(8)),
            Self::LastTab => Shortcut::Tab(TabKey::Last),
            Self::MoveTabLeft => Shortcut::Tab(TabKey::MoveLeft),
            Self::MoveTabRight => Shortcut::Tab(TabKey::MoveRight),
            Self::SplitView => Shortcut::SplitView,
            Self::OtherPane => Shortcut::OtherPane,
            Self::NextSpace => Shortcut::NextSpace,
            Self::PrevSpace => Shortcut::PrevSpace,
            Self::ZoomIn => Shortcut::Page(PageKey::ZoomIn),
            Self::ZoomOut => Shortcut::Page(PageKey::ZoomOut),
            Self::ZoomReset => Shortcut::Page(PageKey::ZoomReset),
            Self::Fullscreen => Shortcut::Page(PageKey::ToggleFullscreen),
            Self::History => Shortcut::History,
            Self::Bookmark => Shortcut::Bookmark(BookmarkKey::Toggle),
            Self::Bookmarks => Shortcut::Bookmark(BookmarkKey::List),
            Self::BookmarksBar => Shortcut::Bookmark(BookmarkKey::Bar),
            Self::Downloads => Shortcut::Downloads,
            Self::Menu => Shortcut::Menu,
            Self::Reader => Shortcut::Reader,
            Self::Pip => Shortcut::PictureInPicture,
            Self::Screenshot => Shortcut::Screenshot,
            Self::ClearData => Shortcut::ClearData,
        }
    }

    /// The action a shortcut belongs to. None for Esc out of fullscreen,
    /// which is not the user's to move.
    fn of(shortcut: Shortcut) -> Option<Self> {
        if matches!(shortcut, Shortcut::Page(PageKey::ExitFullscreen)) {
            return None;
        }
        Self::ALL.into_iter().find(|a| a.shortcut() == shortcut)
    }
}

/// What an action has instead of its default keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Binding {
    Off,
    Keys(Chord),
}

/// Who has keys that are about to be given to another action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Action(Action),
    /// The web view's own find bar.
    Find,
    /// The web view's own print dialog.
    Print,
}

impl Holder {
    pub fn name(self) -> String {
        match self {
            Self::Action(a) => a.name(),
            Self::Find => i18n::t("menu.find").to_string(),
            Self::Print => i18n::t("menu.print").to_string(),
        }
    }
}

/// The user's changes to the default keys. An action that is not in it has its
/// defaults, so an empty map is Taser as it comes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keymap(BTreeMap<Action, Binding>);

impl Keymap {
    pub fn is_default(&self) -> bool {
        self.0.is_empty()
    }

    /// The action the user gave these keys to.
    fn chosen(&self, chord: Chord) -> Option<Action> {
        self.0.iter().find(|(_, b)| **b == Binding::Keys(chord)).map(|(a, _)| *a)
    }

    /// What a key press does. The user's own keys come first; then the
    /// defaults, for the actions that still have theirs.
    pub fn shortcut(&self, vk: u32, mods: Mods, esc_exits: bool) -> Option<Shortcut> {
        // Ctrl+Alt is AltGr: never a shortcut, whatever the map says.
        if mods.ctrl && mods.alt {
            return None;
        }
        if let Some(action) = self.chosen(Chord { vk, mods }) {
            return Some(action.shortcut());
        }
        let shortcut = Shortcut::default_from_key(vk, mods, esc_exits)?;
        match Action::of(shortcut) {
            Some(action) if self.0.contains_key(&action) => None,
            _ => Some(shortcut),
        }
    }

    /// Whether these are keys of Taser as it comes that no action has now:
    /// the user moved or turned off what they did.
    pub fn freed(&self, vk: u32, mods: Mods) -> bool {
        self.shortcut(vk, mods, false).is_none() && Shortcut::default_from_key(vk, mods, false).is_some()
    }

    /// The keys to show for `action`, the first of them in tooltips. Empty
    /// when it has none.
    pub fn keys(&self, action: Action) -> Vec<Chord> {
        match self.0.get(&action) {
            Some(Binding::Off) => Vec::new(),
            Some(Binding::Keys(chord)) => vec![*chord],
            None => {
                let spec = action.spec();
                let free = |all: &[Chord]| -> Vec<Chord> {
                    all.iter().copied().filter(|&c| self.chosen(c).is_none()).collect()
                };
                let main = free(spec.main);
                if main.is_empty() { free(spec.also) } else { main }
            }
        }
    }

    /// The label of `action`'s first keys, if it has any.
    pub fn first_label(&self, action: Action) -> Option<String> {
        self.keys(action).first().map(|c| c.label())
    }

    /// Each action's first keys, by id, for the tooltips and menus of the
    /// interface; and "find" and "print", the web view's own keys, while no
    /// action has taken them.
    pub fn labels(&self) -> BTreeMap<&'static str, String> {
        let mut labels: BTreeMap<_, _> =
            Action::ALL.into_iter().filter_map(|a| Some((a.id(), self.first_label(a)?))).collect();
        for (name, chord) in [("find", ctrl(vk::F)), ("print", ctrl(P))] {
            if self.chosen(chord).is_none() {
                labels.insert(name, chord.label());
            }
        }
        labels
    }

    /// Whether `action` differs from how Taser comes: its own keys were
    /// changed, or another action took one of them.
    pub fn changed(&self, action: Action) -> bool {
        self.0.contains_key(&action) || action.spec().main.iter().any(|&c| self.chosen(c).is_some())
    }

    /// Who would lose `chord` if `action` took it.
    pub fn holder(&self, action: Action, chord: Chord) -> Option<Holder> {
        match self.shortcut(chord.vk, chord.mods, false).and_then(Action::of) {
            Some(other) => (other != action).then_some(Holder::Action(other)),
            None if chord == ctrl(vk::F) => Some(Holder::Find),
            None if chord == ctrl(P) => Some(Holder::Print),
            None => None,
        }
    }

    /// Gives `action` the keys `chord` alone, taking them from whoever had
    /// them. Nothing changes when they are refused.
    pub fn assign(&mut self, action: Action, chord: Chord) -> Result<(), Refusal> {
        chord.check_for(action)?;
        let mut next = self.clone();
        for binding in next.0.values_mut() {
            if *binding == Binding::Keys(chord) {
                *binding = Binding::Off;
            }
        }
        if action.spec().main == [chord] {
            next.0.remove(&action);
        } else {
            next.0.insert(action, Binding::Keys(chord));
        }
        if next.keys(Action::Menu).is_empty() {
            return Err(Refusal::Menu);
        }
        *self = next;
        Ok(())
    }

    /// Why `action` cannot be given `chord`, without giving it.
    pub fn refusal(&self, action: Action, chord: Chord) -> Option<Refusal> {
        self.clone().assign(action, chord).err()
    }

    /// Leaves `action` without keys. The main menu cannot be: it is how
    /// settings is reached.
    pub fn turn_off(&mut self, action: Action) -> Result<(), Refusal> {
        if action == Action::Menu {
            return Err(Refusal::Menu);
        }
        self.0.insert(action, Binding::Off);
        Ok(())
    }

    /// Puts `action` back to its default keys. An action that had been given
    /// one of those goes back to its own, then whoever had one of that one's,
    /// and so on: each returned here has its defaults again.
    pub fn reset(&mut self, action: Action) -> Vec<Action> {
        self.0.remove(&action);
        let mut back = vec![action];
        let mut next = 0;
        loop {
            while let Some(&done) = back.get(next) {
                next += 1;
                let spec = done.spec();
                let holders: Vec<Action> = self
                    .0
                    .iter()
                    .filter(|(_, b)| matches!(b, Binding::Keys(c) if spec.main.contains(c) || spec.also.contains(c)))
                    .map(|(a, _)| *a)
                    .collect();
                for holder in holders {
                    self.0.remove(&holder);
                    back.push(holder);
                }
            }
            // Whoever went back may have left the menu's keys with others.
            if back.contains(&Action::Menu) || !self.keys(Action::Menu).is_empty() {
                break;
            }
            self.0.remove(&Action::Menu);
            back.push(Action::Menu);
        }
        back.remove(0);
        back
    }

    pub fn reset_all(&mut self) {
        self.0.clear();
    }

    /// Whether Ctrl, and whether Alt, is held through a walk of the tabs: the
    /// modifiers of the keys that walk them.
    pub fn walk_mods(&self) -> (bool, bool) {
        let keys = [Action::CycleTab, Action::CycleTabBack].map(|a| self.keys(a));
        let held = keys.iter().flatten().map(|c| c.mods);
        held.fold((false, false), |(c, a), m| (c || m.ctrl, a || m.alt))
    }

    /// The `shortcuts` object of `settings.json`, which is untrusted: an
    /// entry that does not read, is refused or repeats another's keys leaves
    /// that action with its defaults, and an unknown name is ignored.
    fn from_value(value: &serde_json::Value) -> Self {
        let mut map = Self::default();
        // By the actions, not by the file: its size does not set the work.
        for action in Action::ALL {
            let Some(text) = value.get(action.id()).and_then(serde_json::Value::as_str) else {
                continue;
            };
            if text == "off" {
                if action != Action::Menu {
                    map.0.insert(action, Binding::Off);
                }
            } else if let Some(chord) = Chord::read(text)
                && chord.check_for(action).is_ok()
                && map.chosen(chord).is_none()
                && action.spec().main != [chord]
            {
                map.0.insert(action, Binding::Keys(chord));
            }
        }
        if map.keys(Action::Menu).is_empty() {
            map.reset(Action::Menu);
        }
        map
    }
}

impl Serialize for Keymap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(action, binding)| {
            let text = match binding {
                Binding::Off => "off".to_string(),
                Binding::Keys(chord) => chord.write(),
            };
            (action.id(), text)
        }))
    }
}

impl<'de> Deserialize<'de> for Keymap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self::from_value(&serde_json::Value::deserialize(deserializer)?))
    }
}

thread_local! {
    /// The map in use. The UI thread's: keys arrive there.
    static ACTIVE: RefCell<Keymap> = RefCell::new(Keymap::default());
    /// The view whose next keys are being chosen as a shortcut.
    static CAPTURE: Cell<Option<Origin>> = const { Cell::new(None) };
    /// The key last read as a new shortcut, until another press.
    static READ: Cell<Option<u32>> = const { Cell::new(None) };
}

/// `vk` was just read as a new shortcut: while it stays down, its repeats are
/// that same press.
pub fn read_press(vk: u32) {
    READ.set(Some(vk));
}

/// Whether this key-down is such a repeat, which runs nothing. `repeat`: the
/// key was down already. Any fresh press ends it.
pub fn still_read(vk: u32, repeat: bool) -> bool {
    if !repeat {
        READ.set(None);
    }
    READ.get() == Some(vk)
}

/// Makes `map` the one key presses go by.
pub fn publish(map: &Keymap) {
    ACTIVE.with_borrow_mut(|active| active.clone_from(map));
}

/// The script that tells a page of the interface the keys in use:
/// `<object>.keys({...})`, `Keymap::labels`.
pub fn keys_js(object: &str) -> String {
    let labels = ACTIVE.with_borrow(Keymap::labels);
    format!("{object}.keys({})", serde_json::to_string(&labels).unwrap_or_else(|_| "{}".into()))
}

/// `Keymap::shortcut` of the map in use.
pub fn lookup(vk: u32, mods: Mods, esc_exits: bool) -> Option<Shortcut> {
    ACTIVE.with_borrow(|map| map.shortcut(vk, mods, esc_exits))
}

/// `Keymap::freed` of the map in use.
pub fn freed(vk: u32, mods: Mods) -> bool {
    ACTIVE.with_borrow(|map| map.freed(vk, mods))
}

/// Starts (`Some`) or ends taking `origin`'s keys as a new shortcut instead of
/// running them.
pub fn set_capture(origin: Option<Origin>) {
    CAPTURE.set(origin);
}

pub fn capturing(origin: Origin) -> bool {
    CAPTURE.get() == Some(origin)
}

/// Shift, Ctrl, Alt, the Windows keys and the locks: held or toggled, not
/// chosen on their own.
pub fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91 | 0xA0..=0xA5 | 0xE5)
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: u32 = 0x46;

    #[test]
    fn split_view_has_no_keys_until_the_user_gives_it_some() {
        let mut map = Keymap::default();
        for action in [Action::SplitView, Action::OtherPane] {
            assert_eq!(map.keys(action), [], "{action:?}");
            assert!(!map.changed(action), "{action:?}");
        }
        assert_eq!(map.assign(Action::SplitView, ctrl_shift(F)), Ok(()));
        assert_eq!(map.shortcut(F, ctrl_shift(F).mods, false), Some(Shortcut::SplitView));
        assert_eq!(map.keys(Action::SplitView), [ctrl_shift(F)]);
        map.reset(Action::SplitView);
        assert!(map.is_default());
        assert_eq!(map.shortcut(F, ctrl_shift(F).mods, false), None);
    }

    #[test]
    fn keys_an_action_gave_up_are_freed_until_another_takes_them() {
        const F5: u32 = 0x74;
        let mut map = Keymap::default();
        assert!(!map.freed(F5, Mods::default()));
        assert_eq!(map.turn_off(Action::Reload), Ok(()));
        assert!(map.freed(F5, Mods::default()));
        assert_eq!(map.assign(Action::NewTab, key(F5)), Ok(()));
        assert!(!map.freed(F5, Mods::default()));
        // Keys that were never Taser's are not its to take from the web view.
        assert!(!map.freed(F, Mods { ctrl: true, ..Mods::default() }));
    }

    #[test]
    fn the_bookmarks_bar_keys_can_be_moved_and_turned_off() {
        let bar = Some(Shortcut::Bookmark(BookmarkKey::Bar));
        let mut map = Keymap::default();
        assert_eq!(map.keys(Action::BookmarksBar), [ctrl_shift(B)]);
        assert_eq!(map.assign(Action::BookmarksBar, ctrl_shift(F)), Ok(()));
        assert_eq!(map.shortcut(F, ctrl_shift(F).mods, false), bar);
        assert!(map.freed(B, ctrl_shift(B).mods));
        assert_eq!(map.turn_off(Action::BookmarksBar), Ok(()));
        assert_eq!(map.shortcut(F, ctrl_shift(F).mods, false), None);
        assert_eq!(map.shortcut(B, ctrl_shift(B).mods, false), None);
    }

    #[test]
    fn a_press_read_as_a_shortcut_does_not_repeat_into_it() {
        const NEXT: u32 = 0x22;
        assert!(!still_read(NEXT, true), "nothing was read");
        read_press(NEXT);
        assert!(still_read(NEXT, true) && still_read(NEXT, true), "held since it was read");
        assert!(!still_read(F, true), "another key");
        assert!(!still_read(NEXT, false), "pressed afresh");
        assert!(!still_read(NEXT, true), "and held, it repeats as any other");
    }

    /// Every way of holding the three modifiers.
    fn every_mods() -> impl Iterator<Item = Mods> {
        (0..8u8).map(|n| Mods { ctrl: n & 1 != 0, shift: n & 2 != 0, alt: n & 4 != 0 })
    }

    fn every_chord() -> impl Iterator<Item = Chord> {
        (0..=255u32).flat_map(|vk| every_mods().map(move |mods| Chord { vk, mods }))
    }

    /// The keys Taser had before they could be changed (`default_from_key`,
    /// the handler as it was) and the tables of this module say the same, key
    /// by key, and a map nobody changed behaves as that handler.
    #[test]
    fn the_default_map_is_the_old_one_key_by_key() {
        let map = Keymap::default();
        for chord in every_chord() {
            let listed: Vec<Action> = Action::ALL
                .into_iter()
                .filter(|a| a.spec().main.contains(&chord) || a.spec().also.contains(&chord))
                .collect();
            assert!(listed.len() <= 1, "{chord:?} is a default of {listed:?}");
            for esc_exits in [false, true] {
                let esc = chord == key(crate::page_tools::keys::ESCAPE) && esc_exits;
                let table = listed
                    .first()
                    .map(|a| a.shortcut())
                    .or_else(|| esc.then_some(Shortcut::Page(PageKey::ExitFullscreen)));
                let old = Shortcut::default_from_key(chord.vk, chord.mods, esc_exits);
                assert_eq!(old, table, "{chord:?} esc_exits={esc_exits}");
                assert_eq!(map.shortcut(chord.vk, chord.mods, esc_exits), old, "{chord:?}");
            }
        }
    }

    #[test]
    fn every_action_has_its_own_name_in_the_file() {
        let mut seen = std::collections::BTreeSet::new();
        for (i, action) in Action::ALL.into_iter().enumerate() {
            assert_eq!(action as usize, i, "ALL is in the order of the enum");
            assert!(seen.insert(action.id()), "{}", action.id());
            assert_eq!(Action::from_id(action.id()), Some(action));
            assert_eq!(Action::of(action.shortcut()), Some(action));
            assert!(!action.name().is_empty());
        }
        assert_eq!(Action::from_id("exit-fullscreen"), None);
        assert_eq!(Action::of(Shortcut::Page(PageKey::ExitFullscreen)), None);
    }

    #[test]
    fn a_reset_gives_keys_back_along_the_chain() {
        const H: u32 = 0x48;
        let mut map = Keymap::default();
        assert_eq!(map.assign(Action::NewTab, ctrl(H)), Ok(()));
        assert_eq!(map.assign(Action::History, ctrl(vk::W)), Ok(()));
        assert_eq!(map.reset(Action::CloseTab), [Action::History, Action::NewTab]);
        for action in [Action::CloseTab, Action::History, Action::NewTab] {
            assert!(!map.changed(action), "{action:?}");
        }
        assert!(map.is_default());
    }

    #[test]
    fn refuses_what_types_or_belongs_to_windows() {
        let refused = [
            (key(0x41), Refusal::NeedsModifier),
            (shift(0x41), Refusal::NeedsModifier),
            (key(ENTER), Refusal::NeedsModifier),
            (shift(INSERT), Refusal::NeedsModifier),
            (chord(true, false, true, 0x51), Refusal::Typing),
            (chord(true, true, true, F1), Refusal::Typing),
            (ctrl(0x41), Refusal::Typing),
            (ctrl(0x43), Refusal::Typing),
            (ctrl(0x56), Refusal::Typing),
            (ctrl_shift(0x56), Refusal::Typing),
            (ctrl(0x58), Refusal::Typing),
            (ctrl(0x59), Refusal::Typing),
            (ctrl(0x5A), Refusal::Typing),
            (ctrl_shift(0x5A), Refusal::Typing),
            (ctrl(vk::LEFT), Refusal::Typing),
            (ctrl_shift(END), Refusal::Typing),
            (ctrl(BACKSPACE), Refusal::Typing),
            (ctrl(vk::DELETE), Refusal::Typing),
            (alt(NUMPAD0), Refusal::Typing),
            (key(vk::TAB), Refusal::Tab),
            (shift(vk::TAB), Refusal::Tab),
            (alt(vk::TAB), Refusal::Tab),
            (key(0x1B), Refusal::Esc),
            (ctrl(0x1B), Refusal::Esc),
            (alt(ENTER), Refusal::Enter),
            (ctrl(ENTER), Refusal::Enter),
            (ctrl_shift(ENTER), Refusal::Enter),
            (chord(false, true, true, ENTER), Refusal::Enter),
            (alt(F4), Refusal::Windows),
            (alt(SPACE), Refusal::Windows),
            (shift(F10), Refusal::Windows),
            (ctrl(0x10), Refusal::Unusable),
            (ctrl(0x5B), Refusal::Unusable),
            (ctrl(0xFF), Refusal::Unusable),
        ];
        for (chord, why) in refused {
            assert_eq!(chord.check(), Err(why), "{chord:?}");
        }
        for chord in [
            ctrl(vk::T),
            ctrl_shift(0x41),
            alt(0x41),
            alt(vk::LEFT),
            key(F1),
            shift(F12),
            alt(F1),
            ctrl(F4),
            ctrl(vk::TAB),
            ctrl_shift(vk::DELETE),
            ctrl(SPACE),
        ] {
            assert_eq!(chord.check(), Ok(()), "{chord:?}");
        }
        // Its own default keys are always an action's to take back.
        assert_eq!(key(vk::BROWSER_BACK).check(), Err(Refusal::Unusable));
        assert_eq!(key(vk::BROWSER_BACK).check_for(Action::Back), Ok(()));
    }

    #[test]
    fn a_chord_reads_only_as_it_is_written() {
        for chord in every_chord().filter(|c| c.vk > 0) {
            assert_eq!(Chord::read(&chord.write()), Some(chord));
        }
        for text in [
            "",
            "off",
            "ctrl+",
            "ctrl",
            "84+ctrl",
            "shift+ctrl+84",
            "ctrl+ctrl+84",
            "Ctrl+84",
            "ctrl+0",
            "ctrl+084",
            "ctrl+256",
            "ctrl+-1",
            "ctrl++84",
            "ctrl+84 ",
            "ctrl+99999999999999999999999999",
        ] {
            assert_eq!(Chord::read(text), None, "{text}");
        }
    }

    #[test]
    fn labels_the_keys() {
        for (chord, label) in [
            (ctrl_shift(vk::T), "Ctrl+Shift+T"),
            (alt(vk::D), "Alt+D"),
            (chord(false, true, true, 0x39), "Alt+Shift+9"),
            (key(F11), "F11"),
            (ctrl(OEM_PLUS), "Ctrl++"),
            (ctrl(OEM_MINUS), "Ctrl+-"),
            (ctrl(0x30), "Ctrl+0"),
        ] {
            assert_eq!(chord.label(), label);
        }
    }

    #[test]
    fn new_keys_replace_the_old_ones() {
        let mut map = Keymap::default();
        assert_eq!(map.assign(Action::NewTab, ctrl_shift(0x41)), Ok(()));
        assert_eq!(map.shortcut(0x41, ctrl_shift(0x41).mods, false), Some(Shortcut::NewTab));
        assert_eq!(map.shortcut(vk::T, ctrl(vk::T).mods, false), None, "the default keys are free now");
        assert_eq!(map.keys(Action::NewTab), [ctrl_shift(0x41)]);
        assert!(map.changed(Action::NewTab) && !map.changed(Action::CloseTab));
        assert!(map.reset(Action::NewTab).is_empty());
        assert!(map.is_default());
        // Choosing an action's only default keys is going back to it.
        assert_eq!(map.assign(Action::CloseTab, ctrl(vk::W)), Ok(()));
        assert!(map.is_default());
    }

    #[test]
    fn a_conflict_names_who_has_the_keys_and_moves_them() {
        let mut map = Keymap::default();
        assert_eq!(map.holder(Action::NewTab, ctrl(vk::H)), Some(Holder::Action(Action::History)));
        assert_eq!(map.holder(Action::NewTab, ctrl(F)), Some(Holder::Find));
        assert_eq!(map.holder(Action::NewTab, ctrl(P)), Some(Holder::Print));
        assert_eq!(map.holder(Action::History, ctrl(vk::H)), None);
        assert_eq!(map.holder(Action::NewTab, ctrl_shift(0x41)), None);

        assert_eq!(map.assign(Action::NewTab, ctrl(vk::H)), Ok(()));
        assert_eq!(map.shortcut(vk::H, ctrl(vk::H).mods, false), Some(Shortcut::NewTab));
        assert!(map.keys(Action::History).is_empty() && map.changed(Action::History));

        // Moved again: the one who had them by choice is left without keys.
        assert_eq!(map.assign(Action::CloseTab, ctrl(vk::H)), Ok(()));
        assert!(map.keys(Action::NewTab).is_empty());
        assert_eq!(map.holder(Action::NewTab, ctrl(vk::H)), Some(Holder::Action(Action::CloseTab)));

        // Back to the defaults takes History's keys from whoever has them.
        assert_eq!(map.reset(Action::History), [Action::CloseTab]);
        assert_eq!(map.shortcut(vk::H, ctrl(vk::H).mods, false), Some(Shortcut::History));
        assert_eq!(map.shortcut(vk::W, ctrl(vk::W).mods, false), Some(Shortcut::CloseTab));
        map.reset_all();
        assert!(map.is_default());
    }

    #[test]
    fn a_shared_action_keeps_the_keys_nobody_took() {
        let mut map = Keymap::default();
        assert_eq!(map.assign(Action::NewTab, ctrl(vk::L)), Ok(()));
        assert_eq!(map.keys(Action::Address), [alt(vk::D), key(vk::F6)]);
        assert_eq!(map.shortcut(vk::D, alt(vk::D).mods, false), Some(Shortcut::FocusAddress));
        assert_eq!(map.turn_off(Action::Address), Ok(()));
        assert_eq!(map.shortcut(vk::D, alt(vk::D).mods, false), None);
        assert_eq!(map.shortcut(vk::L, ctrl(vk::L).mods, false), Some(Shortcut::NewTab));
    }

    #[test]
    fn the_menu_always_has_keys() {
        let mut map = Keymap::default();
        assert_eq!(map.turn_off(Action::Menu), Err(Refusal::Menu));
        // One of its two can go.
        assert_eq!(map.assign(Action::NewTab, alt(vk::F)), Ok(()));
        assert_eq!(map.keys(Action::Menu), [alt(vk::E)]);
        assert_eq!(map.refusal(Action::CloseTab, alt(vk::E)), Some(Refusal::Menu));
        assert_eq!(map.assign(Action::CloseTab, alt(vk::E)), Err(Refusal::Menu));
        assert_eq!(map.keys(Action::Menu), [alt(vk::E)], "nothing changed");
        // With keys of its own, both of the old ones are free.
        assert_eq!(map.assign(Action::Menu, ctrl_shift(0x41)), Ok(()));
        assert_eq!(map.assign(Action::CloseTab, alt(vk::E)), Ok(()));
        // Reset takes them back and says who lost them.
        let mut also = map.reset(Action::Menu);
        also.sort_unstable();
        assert_eq!(also, [Action::NewTab, Action::CloseTab]);
        assert!(map.is_default());
    }

    #[test]
    fn alt_gr_never_does_anything() {
        let mut map = Keymap::default();
        for (action, chord) in Action::ALL.into_iter().zip((0x41..=0x5A).map(ctrl_shift).chain((F1..=F12).map(key))) {
            let _ = map.assign(action, chord);
        }
        let held = chord(true, false, true, 0x41).mods;
        assert_eq!(map.assign(Action::NewTab, Chord { vk: 0x41, mods: held }), Err(Refusal::Typing));
        for chord in every_chord().filter(|c| c.mods.ctrl && c.mods.alt) {
            assert_eq!(map.shortcut(chord.vk, chord.mods, true), None, "{chord:?}");
            assert_eq!(Keymap::default().shortcut(chord.vk, chord.mods, true), None, "{chord:?}");
        }
    }

    fn read(json: serde_json::Value) -> Keymap {
        serde_json::from_value(json).expect("any value reads")
    }

    #[test]
    fn a_saved_map_is_read_back() {
        let mut map = Keymap::default();
        assert_eq!(map.assign(Action::NewTab, ctrl(vk::H)), Ok(()));
        assert_eq!(map.turn_off(Action::Reader), Ok(()));
        let json = serde_json::to_value(&map).expect("serializes");
        assert_eq!(json, serde_json::json!({ "new-tab": "ctrl+72", "reader": "off" }));
        assert_eq!(read(json), map);
        assert_eq!(serde_json::to_value(Keymap::default()).expect("serializes"), serde_json::json!({}));
    }

    #[test]
    fn a_bad_entry_costs_only_its_own_action() {
        for junk in [
            serde_json::json!(null),
            serde_json::json!(7),
            serde_json::json!("off"),
            serde_json::json!(["new-tab"]),
            serde_json::json!({ "nothing": "ctrl+72" }),
        ] {
            assert!(read(junk.clone()).is_default(), "{junk}");
        }
        for bad in [
            serde_json::json!(84),
            serde_json::json!({ "vk": 84 }),
            serde_json::json!("ctrl+67"),
            serde_json::json!("84"),
            serde_json::json!("ctrl+alt+81"),
            serde_json::json!("ctrl+".repeat(10_000)),
        ] {
            let map = read(serde_json::json!({ "new-tab": bad, "reader": "off" }));
            assert!(!map.changed(Action::NewTab), "{bad}");
            assert!(map.keys(Action::Reader).is_empty(), "{bad}");
        }
        // Two with the same keys: the first of the list keeps them.
        let map = read(serde_json::json!({ "close-tab": "ctrl+shift+65", "new-tab": "ctrl+shift+65" }));
        assert_eq!(map.keys(Action::NewTab), [ctrl_shift(0x41)]);
        assert!(!map.changed(Action::CloseTab));
        // The menu keeps a key whatever the file says.
        let map = read(serde_json::json!({ "menu": "off" }));
        assert!(map.is_default());
        let map = read(serde_json::json!({ "new-tab": "alt+70", "close-tab": "alt+69" }));
        assert_eq!(map.keys(Action::Menu), [alt(vk::F), alt(vk::E)]);
    }
}
