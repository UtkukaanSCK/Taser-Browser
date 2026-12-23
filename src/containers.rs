//! Containers: tabs whose cookies, storage and sign-ins are kept apart, so two
//! accounts of one site can be open side by side (docs/v0.6-design.md,
//! "Containers").
//!
//! A container is a WebView2 profile of its own. A tab is given one when it is
//! made and never changes it. The list is `containers.json`; a profile's name
//! is made from its container's id, never from anything the user typed.

use crate::app::{App, UserEvent};
use crate::i18n;
use crate::site_list::Reply;
use crate::store::{self, Source, Store, Stored};
use crate::tabs::TabId;
use crate::win::WinId;
use serde::{Deserialize, Deserializer, Serialize};
use std::cell::Cell;
use std::num::NonZeroU64;
use std::path::Path;
use std::rc::Rc;
use wry::WebView;

pub const MAX_CONTAINERS: usize = 12;
/// Characters of a container's name.
pub const MAX_NAME: usize = 32;
/// Deleted containers whose data is still to be deleted. Each can cost a
/// hidden webview at quit (`exit_clear`), so there are few: with this many
/// waiting, no used container is deleted.
const MAX_PENDING: usize = 8;
/// The largest id a page's numbers hold exactly.
const MAX_ID: u64 = (1 << 53) - 1;

/// A container's id: never zero, never used twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct ContainerId(NonZeroU64);

impl ContainerId {
    pub fn new(n: u64) -> Option<Self> {
        NonZeroU64::new(n).filter(|n| n.get() <= MAX_ID).map(Self)
    }

    /// An id as a command carries it: digits and nothing else.
    pub fn parse(s: &str) -> Option<Self> {
        if s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok().and_then(Self::new)
    }

    pub fn get(self) -> u64 {
        self.0.get()
    }

    /// The WebView2 profile of the container.
    pub fn profile_name(self) -> String {
        format!("xbc-{}", self.0)
    }
}

impl TryFrom<u64> for ContainerId {
    type Error = &'static str;

    fn try_from(n: u64) -> Result<Self, Self::Error> {
        Self::new(n).ok_or("not a container id")
    }
}

impl From<ContainerId> for u64 {
    fn from(id: ContainerId) -> u64 {
        id.get()
    }
}

/// The colours a container can have. The pages draw them by name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    #[default]
    Blue,
    Turquoise,
    Green,
    Yellow,
    Orange,
    Red,
    Pink,
    Purple,
}

impl Color {
    pub const ALL: [Color; 8] = [
        Color::Blue,
        Color::Turquoise,
        Color::Green,
        Color::Yellow,
        Color::Orange,
        Color::Red,
        Color::Pink,
        Color::Purple,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Color::Blue => "blue",
            Color::Turquoise => "turquoise",
            Color::Green => "green",
            Color::Yellow => "yellow",
            Color::Orange => "orange",
            Color::Red => "red",
            Color::Pink => "pink",
            Color::Purple => "purple",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    pub id: ContainerId,
    /// None: one of the starting four, named in the interface's language.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient_name")]
    name: Option<String>,
    #[serde(default, deserialize_with = "lenient_color")]
    pub color: Color,
    /// A webview of it was made, so there may be data to clear. True unless
    /// the file says otherwise: clearing too much is the safe mistake.
    #[serde(default = "yes", deserialize_with = "unless_false")]
    used: bool,
}

impl Container {
    /// What the interface calls it.
    pub fn name(&self) -> &str {
        match (&self.name, self.id.get()) {
            (Some(name), _) => name,
            (None, 1) => i18n::t("containers.personal"),
            (None, 2) => i18n::t("containers.work"),
            (None, 3) => i18n::t("containers.banking"),
            (None, 4) => i18n::t("containers.shopping"),
            (None, _) => i18n::t("containers.unnamed"),
        }
    }

    /// One of the four Taser starts with: its name can be left to Taser.
    pub fn is_starting(&self) -> bool {
        self.id.get() <= 4
    }
}

fn yes() -> bool {
    true
}

fn unless_false<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)? != serde_json::Value::Bool(false))
}

fn lenient_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_str().map(str::to_owned))
}

fn lenient_color<'de, D: Deserializer<'de>>(d: D) -> Result<Color, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_str().and_then(Color::parse).unwrap_or_default())
}

/// The entries that are containers; one that is not is left out.
fn lenient_containers<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Container>, D::Error> {
    let list = Vec::<serde_json::Value>::deserialize(d)?;
    Ok(list.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

fn lenient_ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ContainerId>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    let serde_json::Value::Array(list) = v else { return Ok(Vec::new()) };
    Ok(list.into_iter().filter_map(|v| v.as_u64().and_then(ContainerId::new)).collect())
}

fn lenient_u64<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    Ok(serde_json::Value::deserialize(d)?.as_u64().unwrap_or_default())
}

/// A name as it is kept: no control or direction characters, `MAX_NAME`
/// characters at most. None when nothing is left.
fn clean_name(name: &str) -> Option<String> {
    let name: String = crate::extensions::clean_text(name).chars().take(MAX_NAME).collect();
    Some(name.trim().to_owned()).filter(|n| !n.is_empty())
}

/// `containers.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ContainerFile {
    /// The smallest id the next new container may get.
    #[serde(default, deserialize_with = "lenient_u64")]
    next: u64,
    /// Required: a file without the list is not this file.
    #[serde(deserialize_with = "lenient_containers")]
    containers: Vec<Container>,
    /// Deleted containers whose profile is still to be deleted.
    #[serde(default, deserialize_with = "lenient_ids")]
    delete: Vec<ContainerId>,
}

impl ContainerFile {
    /// The four containers Taser starts with. `used`: a list was there before,
    /// so their profiles may hold data.
    fn starting(used: bool) -> Self {
        let containers = [(1, Color::Blue), (2, Color::Orange), (3, Color::Green), (4, Color::Pink)]
            .into_iter()
            .filter_map(|(id, color)| Some(Container { id: ContainerId::new(id)?, name: None, color, used }))
            .collect();
        Self { next: 5, containers, delete: Vec::new() }
    }
}

impl Stored for ContainerFile {
    const NAME: &'static str = "containers.json";
    const MAX_BYTES: u64 = 16 * 1024;

    fn sanitize(&mut self) {
        let mut seen = Vec::new();
        self.containers.retain_mut(|c| {
            c.name = c.name.take().and_then(|n| clean_name(&n));
            let first = !seen.contains(&c.id);
            seen.push(c.id);
            first
        });
        self.containers.truncate(MAX_CONTAINERS);
        // One that is also in the list is in use: its data stays.
        let containers = &self.containers;
        let mut kept = Vec::new();
        self.delete.retain(|id| {
            let pending = !containers.iter().any(|c| c.id == *id) && !kept.contains(id);
            kept.push(*id);
            pending
        });
        self.delete.truncate(MAX_PENDING);
    }
}

/// What is told how a purge went.
type Waiter = Box<dyn FnOnce(bool)>;

/// The clear of one deleted container's data: its answer, and who else waits
/// for it (a clear of browsing data goes through pending containers too).
#[derive(Default)]
pub struct Purge {
    answer: Cell<Option<bool>>,
    waiting: Cell<Vec<Waiter>>,
}

impl Purge {
    /// Calls `then` with the answer: now if it is in, else when it comes.
    pub fn when_answered(&self, then: impl FnOnce(bool) + 'static) {
        if let Some(ok) = self.answer.get() {
            return then(ok);
        }
        let mut waiting = self.waiting.take();
        waiting.push(Box::new(then));
        self.waiting.set(waiting);
    }

    fn answered(&self, ok: bool) {
        self.answer.set(Some(ok));
        for then in self.waiting.take() {
            then(ok);
        }
    }
}

/// A deleted container whose data is being cleared.
struct Clearing {
    id: ContainerId,
    /// The hidden webview of its profile that the clear goes through.
    view: WebView,
    purge: Rc<Purge>,
    /// The settings tab that asked for the deletion, told how it ends.
    asked: Option<TabId>,
}

/// What became of taking a container off the list.
#[derive(Debug, PartialEq, Eq)]
pub enum Removal {
    /// It was never used: there is nothing else to delete.
    Gone,
    /// It waits in `pending` until its data is deleted.
    Waiting,
    /// There is no such container.
    NoSuch,
    /// Too many already wait: nothing changed.
    Full,
}

/// What became of a new name.
#[derive(Debug, PartialEq, Eq)]
pub enum Renamed {
    Changed,
    Unchanged,
    /// Only a starting container can do without a name of its own.
    NeedsName,
}

/// The containers, and the file they are kept in.
#[derive(Default)]
pub struct Containers {
    store: Option<Store<ContainerFile>>,
    file: ContainerFile,
    /// The deleted containers whose profile's data is being cleared (`purge`).
    clearing: Vec<Clearing>,
}

impl Containers {
    /// Reads the list; without one, the starting four.
    pub fn open(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self { file: ContainerFile::starting(false), ..Self::default() };
        };
        let mut store = Store::<ContainerFile>::new(dir);
        let loaded = store.load();
        let mut file = match loaded.source {
            Source::File => loaded.value,
            // A backup can be a whole run old, and a container's first use may
            // be missing from it: clearing too much is the safe mistake.
            Source::Backup => {
                let mut file = loaded.value;
                file.containers.iter_mut().for_each(|c| c.used = true);
                file
            }
            // No list yet, or one that could not be read (then it is still
            // there, or was set aside).
            Source::Default => {
                let path = dir.join(ContainerFile::NAME);
                ContainerFile::starting(path.exists() || store::sibling(&path, ".corrupt").exists())
            }
        };
        // A profile on the disk was used whatever the list says: the save that
        // recorded its first use may have failed.
        for c in &mut file.containers {
            c.used |= has_profile_folder(dir, c.id);
        }
        Self { store: Some(store), file, clearing: Vec::new() }
    }

    fn save(&mut self) {
        if let Some(store) = &mut self.store {
            store.save(&self.file);
        }
    }

    pub fn list(&self) -> &[Container] {
        &self.file.containers
    }

    pub fn get(&self, id: ContainerId) -> Option<&Container> {
        self.file.containers.iter().find(|c| c.id == id)
    }

    fn get_mut(&mut self, id: ContainerId) -> Option<&mut Container> {
        self.file.containers.iter_mut().find(|c| c.id == id)
    }

    /// What the strip draws a tab's container from: id to name and colour.
    pub fn strip_json(&self) -> String {
        let of = |c: &Container| (c.id.get().to_string(), serde_json::json!([c.name(), c.color.name()]));
        serde_json::Value::Object(self.list().iter().map(of).collect()).to_string()
    }

    pub fn view(&self) -> View<'_> {
        View {
            list: self.list().iter().map(|c| Row { id: c.id, name: c.name(), color: c.color }).collect(),
            full: self.list().len() >= MAX_CONTAINERS,
        }
    }

    /// The containers that may hold data.
    pub fn used(&self) -> Vec<ContainerId> {
        self.file.containers.iter().filter(|c| c.used).map(|c| c.id).collect()
    }

    /// Deleted containers whose data is still there.
    pub fn pending(&self) -> Vec<ContainerId> {
        self.file.delete.clone()
    }

    /// What a clear of browsing data goes through besides the default
    /// profile: the used containers and the deleted ones still waiting.
    pub fn to_clear(&self) -> Vec<ContainerId> {
        let mut ids = self.used();
        ids.extend(&self.file.delete);
        ids
    }

    /// The purge of the deleted container `id` that is under way, if one is.
    pub fn purging(&self, id: ContainerId) -> Option<&Purge> {
        self.clearing.iter().find(|c| c.id == id).map(|c| &*c.purge)
    }

    /// Adds a container. `now` (seconds) keeps ids from being used again even
    /// if the file is lost. None: the list is full or the name is empty.
    pub fn add(&mut self, color: Color, name: &str, now: u64) -> Option<ContainerId> {
        let name = clean_name(name)?;
        if self.file.containers.len() >= MAX_CONTAINERS {
            return None;
        }
        let taken = self.file.containers.iter().map(|c| c.id).chain(self.file.delete.iter().copied());
        let after = taken.map(|id| id.get().saturating_add(1)).max().unwrap_or_default();
        let id = ContainerId::new(self.file.next.max(now).max(after).max(5))?;
        self.file.next = id.get().saturating_add(1);
        self.file.containers.push(Container { id, name: Some(name), color, used: false });
        self.save();
        Some(id)
    }

    /// Renames a container. An empty name gives a starting one its own name
    /// back and is refused for any other.
    pub fn rename(&mut self, id: ContainerId, name: &str) -> Renamed {
        let name = clean_name(name);
        let Some(c) = self.get_mut(id) else { return Renamed::Unchanged };
        if name.is_none() && !c.is_starting() {
            return Renamed::NeedsName;
        }
        if c.name == name {
            return Renamed::Unchanged;
        }
        c.name = name;
        self.save();
        Renamed::Changed
    }

    pub fn recolor(&mut self, id: ContainerId, color: Color) -> bool {
        let Some(c) = self.get_mut(id).filter(|c| c.color != color) else { return false };
        c.color = color;
        self.save();
        true
    }

    /// Before the container's first webview is made.
    pub fn mark_used(&mut self, id: ContainerId) {
        if let Some(c) = self.get_mut(id).filter(|c| !c.used) {
            c.used = true;
            self.save();
        }
    }

    /// Takes a container off the list. One that was used waits in `pending`
    /// until its data is deleted; no waiting id is ever dropped for it.
    pub fn remove(&mut self, id: ContainerId) -> Removal {
        let Some(i) = self.file.containers.iter().position(|c| c.id == id) else { return Removal::NoSuch };
        let used = self.file.containers[i].used;
        if used && self.file.delete.len() >= MAX_PENDING {
            return Removal::Full;
        }
        self.file.containers.remove(i);
        self.file.next = self.file.next.max(id.get().saturating_add(1));
        if used {
            self.file.delete.push(id);
        }
        self.save();
        if used { Removal::Waiting } else { Removal::Gone }
    }

    /// The deleted container's data is gone.
    pub fn deleted(&mut self, id: ContainerId) {
        self.file.delete.retain(|d| *d != id);
        self.save();
    }
}

/// What the settings page draws of the containers.
#[derive(Serialize)]
pub struct View<'a> {
    list: Vec<Row<'a>>,
    /// No more can be added.
    full: bool,
}

#[derive(Serialize)]
struct Row<'a> {
    id: ContainerId,
    name: &'a str,
    color: Color,
}

/// What the settings page asks of the containers (`st-c*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerCmd {
    Add(Color, String),
    /// An empty name gives a starting container its own name back.
    Rename(ContainerId, String),
    Recolor(ContainerId, Color),
    /// Sent after the page asked to be sure.
    Delete(ContainerId),
}

impl ContainerCmd {
    /// The argument of the message `name`. Anything unknown, malformed or
    /// too long is None.
    pub fn parse(name: &str, arg: &str) -> Option<Self> {
        let short = |s: &str| (s.chars().count() <= MAX_NAME).then(|| s.to_owned());
        Some(match name {
            "st-cadd" => {
                let (color, label) = arg.split_once(':')?;
                Self::Add(Color::parse(color)?, short(label)?)
            }
            "st-cname" => {
                let (id, label) = arg.split_once(':')?;
                Self::Rename(ContainerId::parse(id)?, short(label)?)
            }
            "st-ccolor" => {
                let (id, color) = arg.split_once(':')?;
                Self::Recolor(ContainerId::parse(id)?, Color::parse(color)?)
            }
            "st-cdel" => Self::Delete(ContainerId::parse(arg)?),
            _ => return None,
        })
    }
}

/// Carries out what the settings tab `tab` asked. The answer is the status it
/// words; empty for one that needs none.
pub fn on_command(app: &mut App, tab: TabId, cmd: ContainerCmd) -> &'static str {
    let status = match cmd {
        ContainerCmd::Add(color, name) => match app.containers.add(color, &name, crate::history::now_secs()) {
            Some(_) => "container-added",
            None => "container-refused",
        },
        ContainerCmd::Rename(id, name) => match app.containers.rename(id, &name) {
            Renamed::Changed => "container-renamed",
            Renamed::Unchanged => "",
            Renamed::NeedsName => "container-name-needed",
        },
        ContainerCmd::Recolor(id, color) if app.containers.recolor(id, color) => "container-recolored",
        ContainerCmd::Recolor(..) => "",
        ContainerCmd::Delete(id) => delete(app, tab, id),
    };
    // Every strip draws the names and colours.
    app.mark_all_dirty();
    status
}

/// Whether `name`, a profile's name as WebView2 reports it, is a container's:
/// only such a profile is ever deleted.
pub fn is_container_profile(name: &str) -> bool {
    name.get(..4).is_some_and(|start| start.eq_ignore_ascii_case("xbc-"))
}

/// Whether the container's profile has a folder under `dir`, the folder
/// WebView2 keeps its data in. A link in the folder's place is not followed.
fn has_profile_folder(dir: &Path, id: ContainerId) -> bool {
    let folder = dir.join("EBWebView").join(format!("WV2Profile_{}", id.profile_name()));
    folder.symlink_metadata().is_ok_and(|m| m.is_dir())
}

/// Whether the view really is in the container's profile. A runtime that
/// cannot make one gives the default profile without an error.
pub fn is_in(view: &WebView, id: ContainerId) -> bool {
    crate::native::profile_name(view).is_some_and(|n| n.eq_ignore_ascii_case(&id.profile_name()))
}

/// A hidden webview with nothing loaded in the container's profile, to clear
/// or delete its data through. Never one of another profile.
pub fn scratch_view(app: &mut App, id: ContainerId) -> Option<WebView> {
    let view = crate::exit_clear::scratch_view_in(app, Some(id.profile_name()))?;
    is_in(&view, id).then_some(view)
}

/// Deletes a container: its tabs are closed, it leaves the list, and its
/// profile (cookies, site data, sign-ins) is deleted. The answer is the status
/// for the settings tab `asked`, which hears again when a clear it started
/// ends (`cleared`).
pub fn delete(app: &mut App, asked: TabId, id: ContainerId) -> &'static str {
    let removal = app.containers.remove(id);
    match removal {
        Removal::NoSuch => return "",
        Removal::Full => return "container-delete-full",
        Removal::Gone | Removal::Waiting => {}
    }
    let tabs: Vec<(WinId, TabId)> = app
        .wins
        .iter()
        .flat_map(|(win, w)| {
            let of_it = w.tabs.ids().filter(|t| w.tabs.get(*t).is_some_and(|t| t.container == Some(id)));
            of_it.map(move |t| (win, t))
        })
        .collect();
    let current = app.win_id();
    for (win, tab) in tabs {
        if app.wins.select(win) {
            // Moving the keyboard to another window, now or when a webview is
            // made for its next tab, would bring it up over the settings page
            // this was asked from.
            app.views_unfocused = win != current;
            app.close_tab(tab, false);
            if win != current {
                app.win_mut().focus_pending = false;
            }
        }
    }
    app.views_unfocused = false;
    app.wins.select(current);
    crate::downloads::drop_container(app, id);
    app.closed.forget_container(id);
    match removal {
        Removal::Waiting if purge(app, id, Some(asked)) => "container-deleting",
        Removal::Waiting => "container-delete-later",
        Removal::Gone | Removal::NoSuch | Removal::Full => "container-deleted",
    }
}

/// Deletes the data of a deleted container. Its profile is deleted only once
/// its data is cleared (`cleared`): until both are done the id stays in the
/// file, and the next start tries again. False if the clear did not start.
fn purge(app: &mut App, id: ContainerId, asked: Option<TabId>) -> bool {
    if !app.containers.pending().contains(&id) {
        return false;
    }
    let Some(view) = scratch_view(app, id) else {
        log!("a deleted container's data is still there; tried again at the next start");
        return false;
    };
    let purge = Rc::new(Purge::default());
    let (waiters, proxy) = (purge.clone(), app.proxy().clone());
    // Sent even if WebView2 lets go of the handler without calling it.
    let reply = Reply::new(move |ok| {
        waiters.answered(ok);
        let _ = proxy.send_event(UserEvent::ContainerCleared(id, ok));
    });
    crate::native::clear_whole_profile(&view, move |ok| reply.value.set(ok));
    app.containers.clearing.push(Clearing { id, view, purge, asked });
    true
}

/// The answer to `purge`'s clear.
pub fn cleared(app: &mut App, id: ContainerId, ok: bool) {
    let Some(i) = app.containers.clearing.iter().position(|c| c.id == id) else { return };
    let Clearing { view, asked, .. } = app.containers.clearing.swap_remove(i);
    let gone = ok && crate::native::delete_profile(&view);
    if gone {
        app.containers.deleted(id);
    } else {
        log!("a deleted container's data is still there; tried again at the next start");
    }
    if let Some(tab) = asked {
        crate::settings::on_container_purged(app, tab, gone);
    }
}

/// At start: what a past run could not delete.
pub fn purge_pending(app: &mut App) {
    for id in app.containers.pending() {
        purge(app, id, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u64) -> ContainerId {
        ContainerId::new(n).expect("a test id is not zero")
    }

    fn starting() -> Containers {
        Containers { file: ContainerFile::starting(false), ..Containers::default() }
    }

    fn read(json: &str) -> Option<ContainerFile> {
        let mut file: ContainerFile = serde_json::from_str(json).ok()?;
        file.sanitize();
        Some(file)
    }

    #[test]
    fn an_id_is_plain_digits_and_never_zero() {
        assert_eq!(ContainerId::parse("7"), Some(id(7)));
        for bad in ["", "0", "07", "+7", "-1", " 7", "7 ", "7a", "1.5", "9007199254740992", "99999999999999999999"] {
            assert_eq!(ContainerId::parse(bad), None, "{bad:?}");
        }
        assert_eq!(id(12).profile_name(), "xbc-12");
    }

    #[test]
    fn a_colour_is_written_as_it_is_parsed() {
        for c in Color::ALL {
            assert_eq!(serde_json::to_string(&c).expect("a unit variant"), format!("\"{}\"", c.name()));
            assert_eq!(Color::parse(c.name()), Some(c));
        }
        assert_eq!(Color::parse("Blue"), None);
    }

    #[test]
    fn a_new_id_is_never_one_that_was_used() {
        let mut c = starting();
        let a = c.add(Color::Red, "A", 1_000).expect("room for one");
        assert_eq!(a, id(1_000));
        c.mark_used(a);
        assert_eq!(c.remove(a), Removal::Waiting);
        // Not the deleted one again, even with the clock behind.
        let b = c.add(Color::Red, "B", 10).expect("room for one");
        assert_eq!(b, id(1_001));
        assert_eq!(c.pending(), vec![a]);
        c.deleted(a);
        assert_eq!(c.pending(), vec![]);
    }

    #[test]
    fn the_list_and_names_are_bounded() {
        let mut c = starting();
        assert_eq!(c.add(Color::Blue, "  \u{202E} ", 1), None, "nothing left of the name");
        let long = c.add(Color::Blue, &"ş".repeat(100), 1).expect("room");
        assert_eq!(c.get(long).map(|c| c.name().chars().count()), Some(MAX_NAME));
        while c.add(Color::Blue, "x", 1).is_some() {}
        assert_eq!(c.list().len(), MAX_CONTAINERS);
    }

    #[test]
    fn only_a_starting_container_can_lose_its_own_name() {
        let mut c = starting();
        assert_eq!(c.rename(id(1), "Home"), Renamed::Changed);
        assert_eq!(c.get(id(1)).map(Container::name), Some("Home"));
        assert_eq!(c.rename(id(1), "Home"), Renamed::Unchanged);
        assert_eq!(c.rename(id(1), ""), Renamed::Changed);
        assert_eq!(c.get(id(1)).and_then(|c| c.name.as_deref()), None);
        let mine = c.add(Color::Blue, "Mine", 9).expect("room");
        assert_eq!(c.rename(mine, "   "), Renamed::NeedsName);
        assert_eq!(c.get(mine).map(Container::name), Some("Mine"));
        assert_eq!(c.rename(id(999), "x"), Renamed::Unchanged);
    }

    #[test]
    fn a_container_never_used_leaves_nothing_to_delete() {
        let mut c = starting();
        assert_eq!(c.used(), vec![]);
        assert_eq!(c.remove(id(2)), Removal::Gone);
        assert_eq!(c.pending(), vec![]);
        c.mark_used(id(3));
        assert_eq!(c.used(), vec![id(3)]);
        assert_eq!(c.remove(id(2)), Removal::NoSuch, "already gone");
    }

    #[test]
    fn a_clear_goes_through_used_and_waiting_containers() {
        let mut c = starting();
        c.mark_used(id(1));
        c.mark_used(id(3));
        assert_eq!(c.remove(id(3)), Removal::Waiting);
        assert_eq!(c.to_clear(), vec![id(1), id(3)], "never the unused 2 and 4");
    }

    #[test]
    fn with_too_many_waiting_a_used_container_is_not_deleted() {
        let mut c = starting();
        let mut waiting = Vec::new();
        for n in 0..MAX_PENDING {
            let new = c.add(Color::Red, "x", 100 + n as u64).expect("room");
            c.mark_used(new);
            assert_eq!(c.remove(new), Removal::Waiting);
            waiting.push(new);
        }
        c.mark_used(id(1));
        assert_eq!(c.remove(id(1)), Removal::Full);
        assert!(c.get(id(1)).is_some(), "it stays in the list");
        assert_eq!(c.pending(), waiting, "no waiting id is lost");
        assert_eq!(c.remove(id(2)), Removal::Gone, "one never used has nothing to wait for");
        c.deleted(waiting[0]);
        assert_eq!(c.remove(id(1)), Removal::Waiting);
    }

    #[test]
    fn everyone_waiting_for_a_purge_hears_its_answer_once() {
        let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
        let waiter = |name: &'static str| {
            let heard = heard.clone();
            move |ok| heard.borrow_mut().push((name, ok))
        };
        let purge = Purge::default();
        purge.when_answered(waiter("before"));
        assert!(heard.borrow().is_empty());
        purge.answered(true);
        purge.when_answered(waiter("after"));
        assert_eq!(*heard.borrow(), vec![("before", true), ("after", true)]);
    }

    #[test]
    fn only_a_containers_profile_may_be_deleted() {
        assert!(is_container_profile(&id(7).profile_name()));
        assert!(is_container_profile("XBC-7"));
        for other in ["", "xbc", "xbui", "XbUi", "XbPrivate", "xbreader", "Default", "şbc-1"] {
            assert!(!is_container_profile(other), "{other:?}");
        }
    }

    /// A folder of its own under the system's temporary one, emptied.
    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("xb-containers-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a temporary folder");
        dir
    }

    #[test]
    fn a_list_read_from_the_backup_counts_every_container_as_used() {
        let dir = temp("backup");
        let list = r#"{"v":1,"containers":[{"id":1,"used":false},{"id":9,"used":false}]}"#;
        std::fs::write(dir.join("containers.json.bak"), list).expect("written");
        assert_eq!(Containers::open(Some(&dir)).used(), vec![id(1), id(9)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn without_a_list_a_starting_profile_on_the_disk_counts_as_used() {
        let dir = temp("no-list");
        assert_eq!(Containers::open(Some(&dir)).used(), vec![]);
        // Not a container Taser starts with.
        std::fs::create_dir_all(dir.join("EBWebView").join("WV2Profile_xbc-9")).expect("made");
        assert_eq!(Containers::open(Some(&dir)).used(), vec![]);
        std::fs::create_dir_all(dir.join("EBWebView").join("WV2Profile_xbc-3")).expect("made");
        assert_eq!(Containers::open(Some(&dir)).used(), vec![id(3)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_profile_on_the_disk_is_cleared_though_the_list_says_never_used() {
        let dir = temp("listed-folder");
        let list = r#"{"v":1,"containers":[{"id":3,"used":false},{"id":9,"used":false},{"id":10,"used":false}]}"#;
        std::fs::write(dir.join("containers.json"), list).expect("written");
        let profiles = dir.join("EBWebView");
        std::fs::create_dir_all(profiles.join("WV2Profile_xbc-9")).expect("made");
        // Not a folder, so not a profile.
        std::fs::write(profiles.join("WV2Profile_xbc-10"), "").expect("written");
        assert_eq!(Containers::open(Some(&dir)).to_clear(), vec![id(9)]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_hostile_file_is_cut_to_size_and_loses_nothing_it_should_keep() {
        let file = read(
            r#"{"v":1,"next":"x","containers":[
                {"id":0},{"id":-1},{"id":"3"},7,null,
                {"id":5,"name":"a\u0000b\u202e","color":"chartreuse","used":"no"},
                {"id":5,"name":"second"},
                {"id":6,"name":17,"used":false}
            ],"delete":[5,8,8,0,"9",null]}"#,
        )
        .expect("an object with a list");
        assert_eq!(file.next, 0);
        assert_eq!(file.containers.len(), 2);
        assert_eq!(file.containers[0].name.as_deref(), Some("ab"));
        assert_eq!(file.containers[0].color, Color::Blue);
        assert!(file.containers[0].used, "not the word false");
        assert_eq!(file.containers[1].name, None);
        assert!(!file.containers[1].used);
        assert_eq!(file.delete, vec![id(8)], "a container in the list is not deleted");

        let many: Vec<String> = (1..200).map(|n| format!(r#"{{"id":{n}}}"#)).collect();
        let file = read(&format!(r#"{{"containers":[{}]}}"#, many.join(","))).expect("a list");
        assert_eq!(file.containers.len(), MAX_CONTAINERS);
    }

    #[test]
    fn a_file_without_a_list_is_not_read() {
        for bad in [r#"{"v":1}"#, r#"{"containers":{}}"#, r#"{"containers":null}"#, "[]", "{"] {
            assert!(read(bad).is_none(), "{bad}");
        }
        assert!(read(r#"{"containers":[]}"#).is_some_and(|f| f.containers.is_empty()));
    }

    #[test]
    fn the_longest_list_fits_the_size_limit() {
        let mut c = starting();
        while c.add(Color::Turquoise, &"\"".repeat(MAX_NAME), MAX_ID - 100).is_some() {}
        c.file.delete = vec![id(MAX_ID); MAX_PENDING];
        let bytes = serde_json::to_vec(&c.file).expect("plain data");
        assert!((bytes.len() as u64) < ContainerFile::MAX_BYTES - 16, "{}", bytes.len());
    }
}
