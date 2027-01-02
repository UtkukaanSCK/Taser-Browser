//! What the user chose for the new tab page: its background (which the strip
//! can wear too, `wallpaper`), the parts it shows, the rows of tiles and
//! their own shortcuts (`newtab` in settings.json), the commands of the
//! settings page that change them, and the picture kept for the background
//! (`newtab_picture`), which is picked, read and removed on threads of their
//! own.

use crate::app::{App, UserEvent};
use crate::newtab_picture::{self as picture, Picture, Problem};
use crate::settings::{MAX_HOME, home_address, lenient_default, lenient_off, lenient_on, render_all};
use crate::tabs::TabId;
use crate::theme::{self, Rgb, ThemeId};
use crate::wallpaper::{self, Backdrop, Wallpaper};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The user's own shortcuts at most.
pub const MAX_SHORTCUTS: usize = 20;
/// Characters of a shortcut's title at most.
pub const MAX_TITLE: usize = 64;
/// Bytes of a shortcut's address at most. With the count and the title it
/// keeps them well within settings.json's size limit.
pub const MAX_ADDRESS: usize = 1024;

/// What is behind the page.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Background {
    /// The theme's page colour.
    #[default]
    Theme,
    /// `NewTabSettings::colour`.
    Colour,
    /// The picture kept in the profile; without one, as `Theme`.
    Picture,
    /// The ready wallpaper `NewTabSettings::wallpaper`.
    Wallpaper,
}

impl Background {
    pub const ALL: [Self; 4] = [Self::Theme, Self::Colour, Self::Picture, Self::Wallpaper];

    pub fn id(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::Colour => "colour",
            Self::Picture => "picture",
            Self::Wallpaper => "wallpaper",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == id)
    }
}

/// An opaque colour, written `#rrggbb` and nothing else.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(into = "String", try_from = "String")]
pub struct Colour([u8; 3]);

impl Colour {
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
        Some(Self([r, g, b]))
    }

    pub fn rgb(self) -> [u8; 3] {
        self.0
    }
}

impl Default for Colour {
    fn default() -> Self {
        Self([0x5b, 0x7a, 0x99])
    }
}

impl std::fmt::Display for Colour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [r, g, b] = self.0;
        write!(f, "#{r:02x}{g:02x}{b:02x}")
    }
}

impl From<Colour> for String {
    fn from(colour: Colour) -> String {
        colour.to_string()
    }
}

impl TryFrom<String> for Colour {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("not a colour")
    }
}

/// The rows of tiles each list of sites and bookmarks has.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(into = "u8", try_from = "u8")]
pub enum Rows {
    One,
    #[default]
    Two,
    Three,
}

impl Rows {
    pub fn from_number(n: u8) -> Option<Self> {
        match n {
            1 => Some(Self::One),
            2 => Some(Self::Two),
            3 => Some(Self::Three),
            _ => None,
        }
    }

    pub fn number(self) -> u8 {
        match self {
            Self::One => 1,
            Self::Two => 2,
            Self::Three => 3,
        }
    }

    /// Tiles per list: five fit a row of the page's width, and two rows are
    /// eight (five and three), as the page has had them.
    pub fn tiles(self) -> usize {
        match self {
            Self::One => 5,
            Self::Two => 8,
            Self::Three => 15,
        }
    }
}

impl From<Rows> for u8 {
    fn from(rows: Rows) -> u8 {
        rows.number()
    }
}

impl TryFrom<u8> for Rows {
    type Error = &'static str;

    fn try_from(n: u8) -> Result<Self, Self::Error> {
        Self::from_number(n).ok_or("not a number of rows")
    }
}

/// A part of the page that can be hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Name,
    Clock,
    Search,
    Sites,
    Bookmarks,
}

impl Part {
    pub const ALL: [Self; 5] = [Self::Name, Self::Clock, Self::Search, Self::Sites, Self::Bookmarks];

    pub fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Clock => "clock",
            Self::Search => "search",
            Self::Sites => "sites",
            Self::Bookmarks => "bookmarks",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// A shortcut the user made: a web address and what it is called.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct OwnShortcut {
    /// Empty: the page names it after its site.
    title: String,
    url: String,
}

/// Why a typed shortcut is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    NotAnAddress,
    /// The address is over `MAX_ADDRESS`. It is never cut to fit: that would
    /// be another address.
    TooLong,
}

impl Refused {
    /// The status the settings page is told it with.
    fn status(self) -> &'static str {
        match self {
            Self::NotAnAddress => "nt-address-bad",
            Self::TooLong => "nt-address-long",
        }
    }
}

impl OwnShortcut {
    /// `address` is read as the address bar reads it, and kept only if it
    /// is a web page's; `title` is trimmed, cleared of control characters
    /// and cut to `MAX_TITLE`.
    pub fn new(title: &str, address: &str) -> Result<Self, Refused> {
        // (Asked first: what is far too long is read as no address at all.)
        if address.trim().len() > MAX_ADDRESS {
            return Err(Refused::TooLong);
        }
        let url = home_address(address).filter(|u| !u.chars().any(char::is_control)).ok_or(Refused::NotAnAddress)?;
        if url.len() > MAX_ADDRESS {
            return Err(Refused::TooLong);
        }
        let title: String = title.trim().chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect();
        Ok(Self { title: title.trim_end().to_string(), url })
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

/// The `newtab` object of settings.json. The default is the page as it was
/// before there was a choice.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct NewTabSettings {
    #[serde(deserialize_with = "lenient_default")]
    pub background: Background,
    #[serde(deserialize_with = "lenient_default")]
    pub colour: Colour,
    /// Kept while another background is chosen.
    #[serde(deserialize_with = "lenient_default")]
    pub wallpaper: Wallpaper,
    /// A wallpaper or picture is shown behind the tabs and toolbar too.
    #[serde(deserialize_with = "lenient_on")]
    pub behind_tabs: bool,
    /// The colour the kept picture has most of, as last read: the theme can
    /// follow the picture from the first paint, before it is read again.
    #[serde(deserialize_with = "lenient_default", skip_serializing_if = "Option::is_none")]
    pub picture_colour: Option<Rgb>,
    /// The wordmark.
    #[serde(deserialize_with = "lenient_on")]
    pub name: bool,
    #[serde(deserialize_with = "lenient_off")]
    pub clock: bool,
    #[serde(deserialize_with = "lenient_on")]
    pub search: bool,
    /// The most visited sites.
    #[serde(deserialize_with = "lenient_on")]
    pub sites: bool,
    #[serde(deserialize_with = "lenient_on")]
    pub bookmarks: bool,
    #[serde(deserialize_with = "lenient_default")]
    pub rows: Rows,
    #[serde(deserialize_with = "lenient_shortcuts")]
    pub shortcuts: Vec<OwnShortcut>,
}

impl Default for NewTabSettings {
    fn default() -> Self {
        Self {
            background: Background::default(),
            colour: Colour::default(),
            wallpaper: Wallpaper::default(),
            behind_tabs: true,
            picture_colour: None,
            name: true,
            clock: false,
            search: true,
            sites: true,
            bookmarks: true,
            rows: Rows::default(),
            shortcuts: Vec::new(),
        }
    }
}

/// Each shortcut that reads as one, up to `MAX_SHORTCUTS`: a bad one costs
/// only itself.
fn lenient_shortcuts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<OwnShortcut>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    let one = |v: &serde_json::Value| {
        let text = |key| v.get(key).and_then(serde_json::Value::as_str);
        OwnShortcut::new(text("title").unwrap_or_default(), text("url")?).ok()
    };
    Ok(value.as_array().map_or_else(Vec::new, |all| all.iter().filter_map(one).take(MAX_SHORTCUTS).collect()))
}

impl NewTabSettings {
    fn part(&mut self, part: Part) -> &mut bool {
        match part {
            Part::Name => &mut self.name,
            Part::Clock => &mut self.clock,
            Part::Search => &mut self.search,
            Part::Sites => &mut self.sites,
            Part::Bookmarks => &mut self.bookmarks,
        }
    }

    /// The wallpaper choices as they started. A colour or a picture chosen
    /// as the background stays.
    pub fn reset_wallpaper(&mut self) {
        let default = Self::default();
        (self.wallpaper, self.behind_tabs) = (default.wallpaper, default.behind_tabs);
        if self.background == Background::Wallpaper {
            self.background = default.background;
        }
    }

    /// The colour of what is behind the page, if it has one.
    pub fn seed(&self) -> Option<Rgb> {
        match self.background {
            Background::Theme => None,
            Background::Picture => self.picture_colour,
            Background::Colour => Some(Rgb(self.colour.rgb())),
            Background::Wallpaper => Some(self.wallpaper.seed()),
        }
    }

    /// Whether the words on the background are white, not black. A picture goes
    /// by its main colour; before that is known they are white.
    pub fn light_text(&self) -> bool {
        match self.background {
            Background::Wallpaper => self.wallpaper.light_text(),
            _ => self.seed().is_none_or(Rgb::takes_light_text),
        }
    }

    /// The colour a blank tab starts in, when the page has one of its own.
    pub fn blank_colour(&self) -> Option<(u8, u8, u8, u8)> {
        let [r, g, b] = self.colour.rgb();
        (self.background == Background::Colour).then_some((r, g, b, 0xff))
    }
}

/// A command of the settings page's "New tab page" section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewTabCmd {
    Background(Background),
    /// A colour was picked: it is the background from now.
    Colour(Colour),
    /// A ready wallpaper was picked: it is the background from now.
    Wallpaper(Wallpaper),
    /// Whether the strip shows the wallpaper or picture too.
    BehindTabs(bool),
    Show(Part, bool),
    Rows(Rows),
    /// Open the dialog that picks the picture.
    Pick,
    RemovePicture,
    /// A shortcut as typed; checked when it is taken (`OwnShortcut::new`).
    Add {
        title: String,
        address: String,
    },
    Edit {
        index: usize,
        title: String,
        address: String,
    },
    /// One place up (`up`) or down.
    Move {
        index: usize,
        up: bool,
    },
    Delete(usize),
    /// The background, the wallpaper, the parts and the rows as they
    /// started. The user's shortcuts and the kept picture, with its colour,
    /// stay.
    Reset,
}

/// What a command leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// The choices changed: they are saved, and the page told this status.
    Changed(&'static str),
    /// Nothing changed; the page is told this status.
    Unchanged(&'static str),
    /// The picture's: a thread of its own does it.
    Pick,
    RemovePicture,
}

impl NewTabSettings {
    /// Does to the choices what `cmd` asks. `has_picture`: there is a
    /// picture to show.
    pub fn apply(&mut self, cmd: NewTabCmd, has_picture: bool) -> Effect {
        use Effect::{Changed, Unchanged};
        match cmd {
            NewTabCmd::Background(Background::Picture) if !has_picture => return Unchanged(""),
            NewTabCmd::Background(background) => self.background = background,
            NewTabCmd::Colour(colour) => {
                self.colour = colour;
                self.background = Background::Colour;
            }
            NewTabCmd::Wallpaper(wallpaper) => {
                self.wallpaper = wallpaper;
                self.background = Background::Wallpaper;
            }
            NewTabCmd::BehindTabs(on) => self.behind_tabs = on,
            NewTabCmd::Show(part, on) => *self.part(part) = on,
            NewTabCmd::Rows(rows) => self.rows = rows,
            NewTabCmd::Pick => return Effect::Pick,
            NewTabCmd::RemovePicture => return Effect::RemovePicture,
            NewTabCmd::Add { title, address } => {
                if self.shortcuts.len() >= MAX_SHORTCUTS {
                    return Unchanged("nt-full");
                }
                match OwnShortcut::new(&title, &address) {
                    Ok(shortcut) => self.shortcuts.push(shortcut),
                    Err(refused) => return Unchanged(refused.status()),
                }
                return Changed("nt-added");
            }
            NewTabCmd::Edit { index, title, address } => {
                let Some(old) = self.shortcuts.get_mut(index) else { return Unchanged("") };
                match OwnShortcut::new(&title, &address) {
                    Ok(new) => *old = new,
                    Err(refused) => return Unchanged(refused.status()),
                }
            }
            NewTabCmd::Move { index, up } => {
                let other = if up { index.checked_sub(1) } else { index.checked_add(1) };
                let len = self.shortcuts.len();
                let Some(other) = other.filter(|&o| o < len && index < len) else { return Unchanged("") };
                self.shortcuts.swap(index, other);
            }
            NewTabCmd::Delete(index) => {
                if index >= self.shortcuts.len() {
                    return Unchanged("");
                }
                self.shortcuts.remove(index);
            }
            NewTabCmd::Reset => {
                let shortcuts = std::mem::take(&mut self.shortcuts);
                *self = Self { shortcuts, picture_colour: self.picture_colour, ..Self::default() };
            }
        }
        Changed("")
    }
}

/// A position in the list of shortcuts, written as plain digits.
fn index(text: &str) -> Option<usize> {
    if text.is_empty() || text.len() > 2 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|&i| i < MAX_SHORTCUTS)
}

/// "1" or "0" and nothing else.
fn switch(text: &str) -> Option<bool> {
    match text {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// "title\naddress", each no longer than the fields of the page allow.
fn typed(text: &str) -> Option<(String, String)> {
    let (title, address) = text.split_once('\n')?;
    let fits = title.chars().count() <= MAX_TITLE * 2 && address.chars().count() <= MAX_HOME;
    fits.then(|| (title.to_string(), address.to_string()))
}

impl NewTabCmd {
    /// The message `name` (`st-nt…`), with its argument if it has one.
    /// Anything unknown, malformed or too long is None.
    pub fn parse(name: &str, arg: Option<&str>) -> Option<Self> {
        let Some(arg) = arg else {
            return match name {
                "st-ntpick" => Some(Self::Pick),
                "st-ntnopic" => Some(Self::RemovePicture),
                "st-ntreset" => Some(Self::Reset),
                _ => None,
            };
        };
        Some(match name {
            "st-ntbg" => Self::Background(Background::from_id(arg)?),
            "st-ntcolor" => Self::Colour(Colour::parse(arg)?),
            "st-ntwall" => Self::Wallpaper(Wallpaper::from_id(arg)?),
            "st-ntbehind" => Self::BehindTabs(switch(arg)?),
            "st-ntshow" => {
                let (part, on) = arg.split_once(':')?;
                Self::Show(Part::from_id(part)?, switch(on)?)
            }
            "st-ntrows" => Self::Rows(match arg {
                "1" => Rows::One,
                "2" => Rows::Two,
                "3" => Rows::Three,
                _ => return None,
            }),
            "st-ntadd" => {
                let (title, address) = typed(arg)?;
                Self::Add { title, address }
            }
            "st-ntedit" => {
                let (at, rest) = arg.split_once('\n')?;
                let (title, address) = typed(rest)?;
                Self::Edit { index: index(at)?, title, address }
            }
            "st-ntmove" => {
                let (at, way) = arg.split_once(':')?;
                let up = match way {
                    "up" => true,
                    "down" => false,
                    _ => return None,
                };
                Self::Move { index: index(at)?, up }
            }
            "st-ntdel" => Self::Delete(index(arg)?),
            _ => return None,
        })
    }
}

/// The picture in the profile, as far as is known.
#[derive(Default)]
enum Kept {
    /// None, or not read yet.
    #[default]
    Nothing,
    /// A file is there and cannot be shown: the user can still remove it.
    Unreadable,
    Shown(Picture),
}

/// What is known of the picture while the browser runs.
#[derive(Default)]
pub struct State {
    picture: Kept,
    /// Counts the pictures shown in this run, from 1: a blank tab's page is
    /// not sent one it already has (`Tab::new_tab_picture`).
    number: u32,
    /// The copy is being read at startup, a dialog is open, or a picture is
    /// being kept or removed: one at a time.
    busy: bool,
}

impl State {
    /// The picture to show, and its number.
    pub fn picture(&self) -> Option<(u32, &str)> {
        match &self.picture {
            Kept::Shown(picture) => Some((self.number, picture.url.as_str())),
            Kept::Nothing | Kept::Unreadable => None,
        }
    }

    /// The image `choice` puts behind the page; None for a plain colour, or
    /// while the picture it names is not there.
    pub fn backdrop(&self, choice: &NewTabSettings) -> Option<Backdrop> {
        match choice.background {
            Background::Theme | Background::Colour => None,
            Background::Picture => self.picture().map(|(number, _)| Backdrop::Picture(number)),
            Background::Wallpaper => Some(Backdrop::Art(choice.wallpaper)),
        }
    }

    fn show(&mut self, picture: Picture) {
        // (Never 0, which is a tab's "none".)
        self.number = self.number.checked_add(1).unwrap_or(1);
        wallpaper::set_picture(Some(picture.jpeg.clone()));
        self.picture = Kept::Shown(picture);
    }

    fn forget(&mut self) {
        wallpaper::set_picture(None);
        self.picture = Kept::Nothing;
    }
}

/// What a thread of the picture's has to say.
#[derive(Debug)]
pub enum PictureEvent {
    /// What an earlier run kept.
    Loaded(picture::Found),
    /// The dialog of settings tab `tab` closed: None if nothing was picked.
    Picked { tab: TabId, outcome: Option<Result<Picture, Problem>> },
    /// The copy was deleted, or could not be.
    Removed { tab: TabId, ok: bool },
}

/// Runs `work` on a thread of its own and sends what it gives to the event
/// loop. The thread ends with that. False when none could be started.
fn spawn(app: &App, work: impl FnOnce() -> PictureEvent + Send + 'static) -> bool {
    let proxy = app.proxy().clone();
    std::thread::Builder::new()
        .name("xb-newtab-picture".into())
        .spawn(move || {
            let _ = proxy.send_event(UserEvent::NewTabPicture(work()));
        })
        .inspect_err(|e| log!("cannot start a thread for the new tab picture: {e}"))
        .is_ok()
}

/// Reads the copy an earlier run kept, off the UI thread. Nothing is picked
/// or removed until it has been read.
pub fn load(app: &mut App) {
    let Some(dir) = crate::store::data_dir() else { return };
    app.settings.new_tab.busy = spawn(app, move || PictureEvent::Loaded(picture::load(&dir)));
}

/// The status a problem is told to the settings page with.
fn status(problem: Problem) -> &'static str {
    match problem {
        Problem::NotAPicture => "nt-picture-bad",
        Problem::TooLarge => "nt-picture-large",
        Problem::NotSaved => "nt-picture-failed",
    }
}

fn pick(app: &mut App, tab: TabId) -> &'static str {
    let owner = crate::native::owner_handle(&app.win().window);
    keep_chosen(app, tab, move || crate::native::pick_file(owner, crate::native::FileDialog::OpenPicture))
}

/// Asks `choose` for a file, off the UI thread, and keeps a copy of it. One
/// such job runs at a time: a second is not started.
fn keep_chosen(app: &mut App, tab: TabId, choose: impl FnOnce() -> Option<PathBuf> + Send + 'static) -> &'static str {
    if app.settings.new_tab.busy {
        return "";
    }
    let Some(dir) = crate::store::data_dir() else { return status(Problem::NotSaved) };
    let started = spawn(app, move || {
        let outcome = choose().map(|path| picture::keep(&path, &dir));
        PictureEvent::Picked { tab, outcome }
    });
    app.settings.new_tab.busy = started;
    if started { "" } else { status(Problem::NotSaved) }
}

/// The self-test stands in for the file dialog, which no script can drive:
/// what follows the choice is what a user's choice goes through.
#[cfg(feature = "selftest")]
pub fn pick_without_a_dialog(app: &mut App, tab: TabId, path: PathBuf) {
    let _ = keep_chosen(app, tab, move || Some(path));
}

fn remove_picture(app: &mut App, tab: TabId) -> &'static str {
    if app.settings.new_tab.busy {
        return "";
    }
    let Some(dir) = crate::store::data_dir() else { return "nt-remove-failed" };
    let started = spawn(app, move || {
        let ok = picture::remove(&dir).inspect_err(|e| log!("cannot delete the new tab picture: {e}")).is_ok();
        PictureEvent::Removed { tab, ok }
    });
    app.settings.new_tab.busy = started;
    if started { "" } else { "nt-remove-failed" }
}

/// Takes the choices to every window: the theme colour with them where it
/// follows the background, and the blank tabs.
fn show_choice(app: &mut App) {
    if app.settings.value.look() == theme::current() {
        crate::newtab::refresh(app);
    } else {
        crate::settings::apply_look(app);
    }
}

/// Saves the settings and shows them.
fn keep_choice(app: &mut App) {
    app.settings.save();
    show_choice(app);
}

/// Carries out a command of settings tab `tab` and gives the status to tell
/// that page.
pub fn on_command(app: &mut App, tab: TabId, cmd: NewTabCmd) -> &'static str {
    let has_picture = app.settings.new_tab.picture().is_some();
    // Choosing a ready wallpaper dresses the interface in its colour too; the
    // theme colour can be changed again afterwards.
    let takes_the_theme = matches!(cmd, NewTabCmd::Wallpaper(_) | NewTabCmd::Background(Background::Wallpaper));
    match app.settings.value.newtab.apply(cmd, has_picture) {
        Effect::Changed(status) => {
            if takes_the_theme {
                app.settings.value.theme = ThemeId::Background;
            }
            keep_choice(app);
            status
        }
        Effect::Unchanged(status) => status,
        Effect::Pick => pick(app, tab),
        Effect::RemovePicture => remove_picture(app, tab),
    }
}

/// A thread of the picture's is done.
pub fn on_picture(app: &mut App, event: PictureEvent) {
    // (No tab: nothing is told, the settings tabs are only drawn again.)
    let nobody = 0;
    match event {
        PictureEvent::Loaded(found) => {
            app.settings.new_tab.busy = false;
            let mut shown = false;
            let colour = match found {
                picture::Found::Nothing => None,
                picture::Found::Unreadable => {
                    app.settings.new_tab.picture = Kept::Unreadable;
                    None
                }
                picture::Found::Picture(picture) => {
                    let colour = picture.colour;
                    app.settings.new_tab.show(picture);
                    shown = true;
                    colour
                }
            };
            // The colour kept for the first paint follows what was found.
            let changed = app.settings.value.newtab.picture_colour != colour;
            if changed {
                app.settings.value.newtab.picture_colour = colour;
                app.settings.save();
            }
            if shown || changed {
                show_choice(app);
            }
            render_all(app, nobody, "");
        }
        PictureEvent::Picked { tab, outcome } => {
            app.settings.new_tab.busy = false;
            let status = match outcome {
                None => "",
                Some(Err(problem)) => status(problem),
                Some(Ok(picture)) => {
                    app.settings.value.newtab.picture_colour = picture.colour;
                    app.settings.new_tab.show(picture);
                    app.settings.value.newtab.background = Background::Picture;
                    keep_choice(app);
                    ""
                }
            };
            render_all(app, tab, status);
        }
        PictureEvent::Removed { tab, ok } => {
            app.settings.new_tab.busy = false;
            if ok {
                app.settings.new_tab.forget();
                app.settings.value.newtab.picture_colour = None;
                if app.settings.value.newtab.background == Background::Picture {
                    app.settings.value.newtab.background = Background::Theme;
                }
                keep_choice(app);
            }
            render_all(app, tab, if ok { "" } else { "nt-remove-failed" });
        }
    }
}

/// What the settings page is told of the new tab page.
#[derive(Serialize)]
pub struct View<'a> {
    background: &'static str,
    colour: String,
    /// The ready wallpaper in use, null while the background is another.
    wallpaper: Option<&'static str>,
    behind_tabs: bool,
    /// There is a picture to show.
    has_picture: bool,
    /// A copy is in the profile and cannot be shown.
    unreadable: bool,
    /// A dialog is open or a picture is being read: its buttons wait.
    busy: bool,
    name: bool,
    clock: bool,
    search: bool,
    sites: bool,
    bookmarks: bool,
    rows: u8,
    /// Your own shortcuts and how many there may be: for the settings page,
    /// which lists them (`without_shortcuts`).
    #[serde(skip_serializing_if = "Option::is_none")]
    shortcuts: Option<&'a [OwnShortcut]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_shortcuts: Option<usize>,
}

impl View<'_> {
    /// The same for a page with no list of your shortcuts (the "Customize"
    /// panel).
    pub fn without_shortcuts(self) -> Self {
        Self { shortcuts: None, max_shortcuts: None, ..self }
    }
}

pub fn view<'a>(choice: &'a NewTabSettings, state: &State) -> View<'a> {
    View {
        background: choice.background.id(),
        colour: choice.colour.to_string(),
        wallpaper: (choice.background == Background::Wallpaper).then(|| choice.wallpaper.id()),
        behind_tabs: choice.behind_tabs,
        has_picture: state.picture().is_some(),
        unreadable: matches!(state.picture, Kept::Unreadable),
        busy: state.busy,
        name: choice.name,
        clock: choice.clock,
        search: choice.search,
        sites: choice.sites,
        bookmarks: choice.bookmarks,
        rows: choice.rows.number(),
        shortcuts: Some(&choice.shortcuts),
        max_shortcuts: Some(MAX_SHORTCUTS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Settings, SettingsCmd};

    fn read(json: &str) -> NewTabSettings {
        serde_json::from_str::<Settings>(json).unwrap().newtab
    }

    #[test]
    fn a_file_without_the_object_or_with_nonsense_reads_as_the_page_it_was() {
        let plain = NewTabSettings::default();
        assert_eq!(read("{}"), plain);
        for bad in [r#"{"newtab":null}"#, r#"{"newtab":7}"#, r#"{"newtab":"picture"}"#, r#"{"newtab":[]}"#] {
            assert_eq!(read(bad), plain, "{bad}");
        }
        let nonsense = r##"{"newtab":{"background":"video","colour":"red","name":"no","clock":1,
            "search":null,"sites":{},"bookmarks":[],"rows":9,"shortcuts":"x"}}"##;
        assert_eq!(read(nonsense), plain);
    }

    #[test]
    fn a_bad_field_or_shortcut_costs_only_itself() {
        let json = r##"{"newtab":{"background":"colour","colour":"#102030","clock":true,"rows":3,"name":"?",
            "shortcuts":[{"title":"A","url":"https://a.test/"},{"title":"B","url":"javascript:alert(1)"},
            {"url":"http://c.test/x"},{"title":5},7,{"title":"D","url":"file:///c:/x"}]}}"##;
        let got = read(json);
        assert_eq!(
            (got.background, got.colour.to_string(), got.rows),
            (Background::Colour, "#102030".into(), Rows::Three)
        );
        assert!(got.clock && got.name);
        let kept: Vec<(&str, &str)> = got.shortcuts.iter().map(|s| (s.title(), s.url())).collect();
        assert_eq!(kept, [("A", "https://a.test/"), ("", "http://c.test/x")]);
        // What is written is read back.
        let settings = Settings { newtab: got.clone(), ..Settings::default() };
        assert_eq!(read(&serde_json::to_string(&settings).unwrap()), got);
    }

    #[test]
    fn shortcuts_are_capped_in_number_title_and_address() {
        let many: Vec<String> = (0..50).map(|i| format!(r#"{{"url":"https://s{i}.test/"}}"#)).collect();
        assert_eq!(
            read(&format!(r#"{{"newtab":{{"shortcuts":[{}]}}}}"#, many.join(","))).shortcuts.len(),
            MAX_SHORTCUTS
        );
        let long = OwnShortcut::new(&"ğ".repeat(200), "example.com").unwrap();
        assert_eq!(long.title().chars().count(), MAX_TITLE);
        assert_eq!(long.url(), "https://example.com");
        assert_eq!(OwnShortcut::new("  a\u{0}b\n ", "https://a.test/").unwrap().title(), "ab");
        for bad in ["", "two words", "about:blank", "javascript:alert(1)", "data:text/html,x", "file:///c:/x"] {
            assert_eq!(OwnShortcut::new("t", bad), Err(Refused::NotAnAddress), "{bad}");
        }
    }

    /// A long address is refused whole, never cut, and said to be long: also
    /// the longest the settings page's field takes, which the message's own
    /// bound lets through.
    #[test]
    fn a_long_address_is_refused_as_long() {
        let address = |len: usize| format!("https://a.test/{}", "a".repeat(len - "https://a.test/".len()));
        assert_eq!(OwnShortcut::new("t", &address(MAX_ADDRESS)).map(|s| s.url().len()), Ok(MAX_ADDRESS));
        assert_eq!(OwnShortcut::new("t", &address(MAX_ADDRESS + 1)), Err(Refused::TooLong));
        // (Short as typed, over once the scheme is put before it.)
        let typed = format!("a.test/{}", "a".repeat(MAX_ADDRESS - 10));
        assert_eq!(OwnShortcut::new("t", &typed), Err(Refused::TooLong));
        for len in [MAX_ADDRESS + 1, MAX_HOME] {
            let message = format!("st-ntadd:t\n{}", address(len));
            let Some(SettingsCmd::NewTab(cmd)) = SettingsCmd::parse_message(&message) else {
                panic!("{len} did not reach the settings");
            };
            let mut choice = NewTabSettings::default();
            assert_eq!(choice.apply(cmd, false), Effect::Unchanged("nt-address-long"), "{len}");
            assert!(choice.shortcuts.is_empty());
        }
    }

    fn shortcuts(names: &[&str]) -> NewTabSettings {
        let one = |name: &&str| OwnShortcut::new(name, &format!("https://{name}.test/")).unwrap();
        NewTabSettings { shortcuts: names.iter().map(one).collect(), ..NewTabSettings::default() }
    }

    fn names(choice: &NewTabSettings) -> Vec<&str> {
        choice.shortcuts.iter().map(OwnShortcut::title).collect()
    }

    #[test]
    fn shortcuts_are_moved_edited_and_deleted() {
        let mut choice = shortcuts(&["a", "b", "c"]);
        assert_eq!(choice.apply(NewTabCmd::Move { index: 1, up: true }, false), Effect::Changed(""));
        assert_eq!(names(&choice), ["b", "a", "c"]);
        assert_eq!(choice.apply(NewTabCmd::Move { index: 1, up: false }, false), Effect::Changed(""));
        assert_eq!(names(&choice), ["b", "c", "a"]);
        let edit = |index, address: &str| NewTabCmd::Edit { index, title: "d".into(), address: address.into() };
        assert_eq!(choice.apply(edit(1, "d.test"), false), Effect::Changed(""));
        assert_eq!((names(&choice), choice.shortcuts[1].url()), (vec!["b", "d", "a"], "https://d.test"));
        assert_eq!(choice.apply(NewTabCmd::Delete(0), false), Effect::Changed(""));
        assert_eq!(names(&choice), ["d", "a"]);
        // What is refused, or names no shortcut, changes nothing.
        let before = choice.clone();
        for (cmd, status) in [
            (edit(0, "not an address"), "nt-address-bad"),
            (edit(0, &"a".repeat(MAX_ADDRESS + 1)), "nt-address-long"),
            (edit(2, "e.test"), ""),
            (NewTabCmd::Move { index: 0, up: true }, ""),
            (NewTabCmd::Move { index: 1, up: false }, ""),
            (NewTabCmd::Move { index: 2, up: true }, ""),
            (NewTabCmd::Delete(2), ""),
            (NewTabCmd::Background(Background::Picture), ""),
        ] {
            assert_eq!(choice.apply(cmd.clone(), false), Effect::Unchanged(status), "{cmd:?}");
            assert_eq!(choice, before, "{cmd:?}");
        }
        let add = NewTabCmd::Add { title: "e".into(), address: "e.test".into() };
        let mut full = shortcuts(&["a"; MAX_SHORTCUTS]);
        assert_eq!(full.apply(add.clone(), false), Effect::Unchanged("nt-full"));
        assert_eq!(full.shortcuts.len(), MAX_SHORTCUTS);
        assert_eq!(choice.apply(add, false), Effect::Changed("nt-added"));
        assert_eq!(names(&choice), ["d", "a", "e"]);
    }

    #[test]
    fn back_to_default_keeps_the_shortcuts() {
        let mut choice = shortcuts(&["a", "b"]);
        for cmd in [
            NewTabCmd::Colour(Colour([1, 2, 3])),
            NewTabCmd::Show(Part::Name, false),
            NewTabCmd::Show(Part::Clock, true),
            NewTabCmd::Show(Part::Search, false),
            NewTabCmd::Show(Part::Sites, false),
            NewTabCmd::Show(Part::Bookmarks, false),
            NewTabCmd::Rows(Rows::One),
        ] {
            assert_eq!(choice.apply(cmd, false), Effect::Changed(""));
        }
        assert_eq!(choice.apply(NewTabCmd::Reset, false), Effect::Changed(""));
        assert_eq!(choice, shortcuts(&["a", "b"]));
    }

    #[test]
    fn a_wallpaper_is_one_of_the_twelve_and_a_bad_field_reads_as_the_default() {
        let got = read(r#"{"newtab":{"background":"wallpaper","wallpaper":"neon","behind_tabs":false}}"#);
        assert_eq!((got.background, got.wallpaper, got.behind_tabs), (Background::Wallpaper, Wallpaper::Neon, false));
        for bad in [r#""Neon""#, r#""../neon""#, r#""""#, "3", "null", "[]", "{}"] {
            let got = read(&format!(r#"{{"newtab":{{"wallpaper":{bad},"behind_tabs":{bad},"clock":true}}}}"#));
            assert_eq!((got.wallpaper, got.behind_tabs, got.clock), (Wallpaper::Aurora, true, true), "{bad}");
        }
        let settings = Settings { newtab: got.clone(), ..Settings::default() };
        assert_eq!(read(&serde_json::to_string(&settings).unwrap()), got, "what is written is read back");
    }

    #[test]
    fn a_wallpaper_is_chosen_has_its_colour_and_goes_back_with_the_theme() {
        let mut choice = NewTabSettings::default();
        assert_eq!(choice.seed(), None);
        assert_eq!(choice.apply(NewTabCmd::Wallpaper(Wallpaper::Ocean), false), Effect::Changed(""));
        assert_eq!((choice.background, choice.seed()), (Background::Wallpaper, Some(Wallpaper::Ocean.seed())));
        assert_eq!(choice.apply(NewTabCmd::BehindTabs(false), false), Effect::Changed(""));
        // Resetting the appearance takes the wallpaper away, not a colour or
        // a picture chosen as the background.
        choice.reset_wallpaper();
        assert_eq!(choice, NewTabSettings::default());
        choice.apply(NewTabCmd::Colour(Colour([1, 2, 3])), false);
        choice.reset_wallpaper();
        assert_eq!((choice.background, choice.seed()), (Background::Colour, Some(Rgb([1, 2, 3]))));
        assert!(choice.light_text(), "white words on near black, whatever the theme");
        // The reset of the new tab page takes both.
        choice.apply(NewTabCmd::Wallpaper(Wallpaper::Mono), false);
        choice.apply(NewTabCmd::BehindTabs(false), false);
        choice.apply(NewTabCmd::Reset, false);
        assert_eq!(choice, NewTabSettings::default());
    }

    #[test]
    fn the_strip_is_given_an_image_only_where_there_is_one() {
        let state = State::default();
        let mut choice = NewTabSettings::default();
        for background in Background::ALL {
            choice.background = background;
            let want = (background == Background::Wallpaper).then_some(Backdrop::Art(Wallpaper::Aurora));
            assert_eq!(state.backdrop(&choice), want, "{background:?}: no picture is kept");
        }
    }

    #[test]
    fn the_picture_colour_is_kept_and_a_bad_one_reads_as_none() {
        let got = read(r##"{"newtab":{"background":"picture","picture_colour":"#0a141e"}}"##);
        assert_eq!((got.picture_colour, got.seed()), (Some(Rgb([10, 20, 30])), Some(Rgb([10, 20, 30]))));
        let settings = Settings { newtab: got.clone(), ..Settings::default() };
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains(r##""picture_colour":"#0a141e""##), "{json}");
        assert_eq!(read(&json), got, "what is written is read back");
        for bad in [r##""#abc""##, r##""#0a141eff""##, r#""0a141e""#, r#""red""#, "660510", "[10,20,30]", "null", "{}"]
        {
            let got = read(&format!(r#"{{"newtab":{{"picture_colour":{bad},"clock":true}}}}"#));
            assert_eq!((got.picture_colour, got.clock), (None, true), "{bad}");
        }
        // The picture stays through a reset, and so does its colour.
        let mut choice = got;
        choice.apply(NewTabCmd::Reset, true);
        choice.reset_wallpaper();
        assert_eq!(choice, NewTabSettings { picture_colour: Some(Rgb([10, 20, 30])), ..NewTabSettings::default() });
        assert_eq!(choice.seed(), None, "not while the picture is not the background");
    }

    #[test]
    fn a_colour_is_six_hex_digits() {
        assert_eq!(Colour::parse("#0aF9ff").map(|c| c.to_string()), Some("#0af9ff".into()));
        for bad in ["", "#", "#12345", "#1234567", "123456", "#12345g", "#+12345", "red", "#fff", "#éééé"] {
            assert_eq!(Colour::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_well_formed_commands_are_read() {
        let parse = |m: &str| SettingsCmd::parse_message(m);
        let cmd = |c| Some(SettingsCmd::NewTab(c));
        assert_eq!(parse("st-ntbg:picture"), cmd(NewTabCmd::Background(Background::Picture)));
        assert_eq!(parse("st-ntcolor:#000000"), cmd(NewTabCmd::Colour(Colour([0; 3]))));
        assert_eq!(parse("st-ntshow:clock:1"), cmd(NewTabCmd::Show(Part::Clock, true)));
        assert_eq!(parse("st-ntrows:3"), cmd(NewTabCmd::Rows(Rows::Three)));
        assert_eq!(parse("st-ntbg:wallpaper"), cmd(NewTabCmd::Background(Background::Wallpaper)));
        assert_eq!(parse("st-ntwall:paper"), cmd(NewTabCmd::Wallpaper(Wallpaper::Paper)));
        assert_eq!(parse("st-ntbehind:0"), cmd(NewTabCmd::BehindTabs(false)));
        assert_eq!(parse("st-ntbehind:1"), cmd(NewTabCmd::BehindTabs(true)));
        assert_eq!(parse("st-ntpick"), cmd(NewTabCmd::Pick));
        assert_eq!(parse("st-ntnopic"), cmd(NewTabCmd::RemovePicture));
        assert_eq!(parse("st-ntreset"), cmd(NewTabCmd::Reset));
        assert_eq!(parse("st-ntadd:A\nhttps://a.test/"), {
            cmd(NewTabCmd::Add { title: "A".into(), address: "https://a.test/".into() })
        });
        assert_eq!(parse("st-ntedit:19\n\na.test"), {
            cmd(NewTabCmd::Edit { index: 19, title: String::new(), address: "a.test".into() })
        });
        assert_eq!(parse("st-ntmove:2:up"), cmd(NewTabCmd::Move { index: 2, up: true }));
        assert_eq!(parse("st-ntdel:0"), cmd(NewTabCmd::Delete(0)));
        let long_title = format!("st-ntadd:{}\na.test", "t".repeat(MAX_TITLE * 2 + 1));
        let long_address = format!("st-ntadd:t\n{}", "a".repeat(MAX_HOME + 1));
        for bad in [
            "st-ntbg",
            "st-ntbg:video",
            r"st-ntpick:C:\x.png",
            "st-ntnopic:1",
            "st-ntcolor:red",
            "st-ntshow:clock",
            "st-ntshow:clock:2",
            "st-ntshow:all:1",
            "st-ntrows:0",
            "st-ntrows:4",
            "st-ntwall",
            "st-ntwall:",
            "st-ntwall:Aurora",
            "st-ntwall:aurora.svg",
            "st-ntwall:../aurora",
            "st-ntwall:aurora:1",
            "st-ntbehind",
            "st-ntbehind:",
            "st-ntbehind:2",
            "st-ntbehind:true",
            "st-ntadd:no new line",
            "st-ntedit:20\nt\na.test",
            "st-ntedit:-1\nt\na.test",
            "st-ntedit:+1\nt\na.test",
            "st-ntedit:1\nt",
            "st-ntmove:1:left",
            "st-ntdel:100",
            "st-ntdel:",
            "st-ntother:1",
            long_title.as_str(),
            long_address.as_str(),
        ] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
