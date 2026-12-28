//! Which of the toolbar's optional buttons are shown, and in what order:
//! settings.json's `toolbar`, chosen in Settings > Appearance.
//!
//! Back, Forward and Reload, the address field and the menu button are always
//! there: the first two hold the tab's history lists and Reload is also the
//! only "Stop", none of which the menu or a key offers. The optional ones are
//! still reached when off (the menu's rows, `menu.rs`), and Downloads is
//! shown all the same while a download is unfinished
//! (`Downloads::unfinished_in`).

use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Entries of one list of the file that are looked at, at most.
const MAX_ENTRIES: usize = 32;

/// A button that can be turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Home,
    Extensions,
    Downloads,
}

impl Button {
    pub const ALL: [Button; 3] = [Button::Home, Button::Extensions, Button::Downloads];

    pub fn id(self) -> &'static str {
        match self {
            Button::Home => "home",
            Button::Extensions => "extensions",
            Button::Downloads => "downloads",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == id)
    }
}

/// What has a place in the order: the buttons, and the address field they
/// stand before or after. The field cannot be turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Address,
    Button(Button),
}

impl Item {
    const DEFAULT_ORDER: [Item; 4] =
        [Item::Button(Button::Home), Item::Address, Item::Button(Button::Extensions), Item::Button(Button::Downloads)];

    pub fn id(self) -> &'static str {
        match self {
            Item::Address => "address",
            Item::Button(b) => b.id(),
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::DEFAULT_ORDER.into_iter().find(|i| i.id() == id)
    }
}

/// The choice: every item once, in order, and the buttons that are off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Toolbar {
    order: [Item; 4],
    /// By `Button as usize`.
    off: [bool; 3],
}

impl Default for Toolbar {
    fn default() -> Self {
        Self { order: Item::DEFAULT_ORDER, off: [false; 3] }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Towards the start of the toolbar (up in the settings list).
    Up,
    Down,
}

/// A message of the settings page about the toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarCmd {
    Show(Button, bool),
    Move(Button, Direction),
    Reset,
}

impl ToolbarCmd {
    /// `st-tbshow:<button>:<0|1>`, `st-tbmove:<button>:<up|down>` or
    /// `st-tbreset`.
    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        if name == "st-tbreset" {
            return arg.is_none().then_some(Self::Reset);
        }
        let (button, value) = arg?.split_once(':')?;
        let button = Button::from_id(button)?;
        match (name, value) {
            ("st-tbshow", "1") => Some(Self::Show(button, true)),
            ("st-tbshow", "0") => Some(Self::Show(button, false)),
            ("st-tbmove", "up") => Some(Self::Move(button, Direction::Up)),
            ("st-tbmove", "down") => Some(Self::Move(button, Direction::Down)),
            _ => None,
        }
    }
}

impl Toolbar {
    pub fn shows(&self, button: Button) -> bool {
        !self.off[button as usize]
    }

    /// Does what the settings page asked. The code is what the page says of it
    /// ("" for nothing: a switch says its own state).
    pub fn apply(&mut self, cmd: ToolbarCmd) -> &'static str {
        match cmd {
            ToolbarCmd::Show(button, on) => {
                self.off[button as usize] = !on;
                ""
            }
            ToolbarCmd::Move(button, direction) => {
                // (Every item is in the order once; none moves past an end.)
                let Some(at) = self.order.iter().position(|&i| i == Item::Button(button)) else { return "" };
                let to = match direction {
                    Direction::Up => at.checked_sub(1),
                    Direction::Down => Some(at + 1).filter(|&to| to < self.order.len()),
                };
                let Some(to) = to else { return "" };
                self.order.swap(at, to);
                "toolbar-moved"
            }
            ToolbarCmd::Reset => {
                *self = Self::default();
                "toolbar-reset"
            }
        }
    }

    fn order_ids(&self) -> [&'static str; 4] {
        self.order.map(Item::id)
    }

    /// What tells the strip: the order, and whether Home is there. The
    /// extensions and downloads buttons also come and go with what they are
    /// for, so their own calls show them (`ext_ui`, `downloads`).
    pub fn strip_script(&self) -> String {
        let order = serde_json::to_string(&self.order_ids()).unwrap_or_else(|_| "[]".into());
        format!("xb.toolbar({order},{})", self.shows(Button::Home))
    }

    /// Lenient: unknown ids and repeats are dropped, what the order lacks
    /// follows it in the default order.
    fn from_value(value: &Value) -> Self {
        let ids = |key: &str| {
            let list = value.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            list.iter().take(MAX_ENTRIES).filter_map(Value::as_str)
        };
        let mut seen = Vec::with_capacity(Item::DEFAULT_ORDER.len());
        for item in ids("order").filter_map(Item::from_id).chain(Item::DEFAULT_ORDER) {
            if !seen.contains(&item) {
                seen.push(item);
            }
        }
        let mut toolbar = Self::default();
        for (slot, item) in toolbar.order.iter_mut().zip(seen) {
            *slot = item;
        }
        for button in ids("hidden").filter_map(Button::from_id) {
            toolbar.off[button as usize] = true;
        }
        toolbar
    }
}

/// `{"order":[…],"hidden":[…]}`: what settings.json holds and the settings
/// page is told.
impl Serialize for Toolbar {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let hidden: Vec<&str> = Button::ALL.into_iter().filter(|&b| !self.shows(b)).map(Button::id).collect();
        let mut out = s.serialize_struct("Toolbar", 2)?;
        out.serialize_field("order", &self.order_ids())?;
        out.serialize_field("hidden", &hidden)?;
        out.end()
    }
}

impl<'de> Deserialize<'de> for Toolbar {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::from_value(&Value::deserialize(d)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Toolbar {
        serde_json::from_str(json).unwrap()
    }

    fn written(toolbar: Toolbar) -> String {
        serde_json::to_string(&toolbar).unwrap()
    }

    #[test]
    fn the_default_is_the_toolbar_as_it_was() {
        let t = Toolbar::default();
        assert_eq!(t.order_ids(), ["home", "address", "extensions", "downloads"]);
        assert!(Button::ALL.into_iter().all(|b| t.shows(b)));
        assert_eq!(t.strip_script(), r#"xb.toolbar(["home","address","extensions","downloads"],true)"#);
    }

    #[test]
    fn a_choice_is_read_back_as_written() {
        let json = r#"{"order":["downloads","address","home","extensions"],"hidden":["home","downloads"]}"#;
        let t = read(json);
        assert_eq!(written(t), json);
        assert!(!t.shows(Button::Home) && t.shows(Button::Extensions) && !t.shows(Button::Downloads));
        assert_eq!(t.strip_script(), r#"xb.toolbar(["downloads","address","home","extensions"],false)"#);
    }

    #[test]
    fn a_hostile_file_reads_as_a_sound_choice() {
        let default = Toolbar::default();
        for json in [
            "null",
            "7",
            r#""toolbar""#,
            "[]",
            "{}",
            r#"{"order":"home","hidden":{"home":true}}"#,
            r#"{"order":[1,null,{},"HOME","menu","back"],"hidden":["address","menu","reload",true]}"#,
        ] {
            assert_eq!(read(json), default, "{json}");
        }
        // Repeats count once, and what is missing follows in the default order.
        let t = read(r#"{"order":["downloads","downloads","nope","extensions"],"hidden":["home","home","x"]}"#);
        assert_eq!(t.order_ids(), ["downloads", "extensions", "home", "address"]);
        assert!(!t.shows(Button::Home) && t.shows(Button::Downloads));
        // Only the first entries of a huge list are looked at.
        let junk = r#""x","#.repeat(MAX_ENTRIES);
        let t = read(&format!(r#"{{"order":[{junk}"downloads"],"hidden":[{junk}"home"]}}"#));
        assert_eq!(t, default);
    }

    #[test]
    fn only_the_known_messages_parse() {
        let p = ToolbarCmd::parse;
        for button in Button::ALL {
            let arg = |v: &str| format!("{}:{v}", button.id());
            assert_eq!(p("st-tbshow", Some(&arg("1"))), Some(ToolbarCmd::Show(button, true)));
            assert_eq!(p("st-tbshow", Some(&arg("0"))), Some(ToolbarCmd::Show(button, false)));
            assert_eq!(p("st-tbmove", Some(&arg("up"))), Some(ToolbarCmd::Move(button, Direction::Up)));
            assert_eq!(p("st-tbmove", Some(&arg("down"))), Some(ToolbarCmd::Move(button, Direction::Down)));
        }
        assert_eq!(p("st-tbreset", None), Some(ToolbarCmd::Reset));
        for (name, arg) in [
            ("st-tbreset", Some("")),
            ("st-tbshow", None),
            ("st-tbshow", Some("home")),
            ("st-tbshow", Some("home:")),
            ("st-tbshow", Some("home:2")),
            ("st-tbshow", Some("home:1:1")),
            ("st-tbshow", Some("address:0")),
            ("st-tbshow", Some("menu:0")),
            ("st-tbmove", Some("address:up")),
            ("st-tbmove", Some("home:left")),
            ("st-tbmove", Some("Home:up")),
            ("st-tbmove", Some(":up")),
            ("st-tbother", Some("home:1")),
        ] {
            assert_eq!(p(name, arg), None, "{name} {arg:?}");
        }
    }

    #[test]
    fn buttons_move_one_place_and_stop_at_the_ends() {
        let mut t = Toolbar::default();
        let up = |t: &mut Toolbar, b| t.apply(ToolbarCmd::Move(b, Direction::Up));
        let down = |t: &mut Toolbar, b| t.apply(ToolbarCmd::Move(b, Direction::Down));
        assert_eq!(up(&mut t, Button::Home), "");
        assert_eq!(down(&mut t, Button::Downloads), "");
        assert_eq!(t, Toolbar::default());
        assert_eq!(down(&mut t, Button::Home), "toolbar-moved");
        assert_eq!(t.order_ids(), ["address", "home", "extensions", "downloads"]);
        assert_eq!(up(&mut t, Button::Downloads), "toolbar-moved");
        assert_eq!(t.order_ids(), ["address", "home", "downloads", "extensions"]);
        assert_eq!(t.apply(ToolbarCmd::Show(Button::Home, false)), "");
        assert!(!t.shows(Button::Home));
        assert_eq!(t.apply(ToolbarCmd::Reset), "toolbar-reset");
        assert_eq!(t, Toolbar::default());
    }
}
