//! Containers: tabs whose cookies, storage and sign-ins are kept apart, so two
//! accounts of one site can be open side by side (docs/v0.6-design.md,
//! "Containers").
//!
//! A container is a WebView2 profile of its own. A tab is given one when it is
//! made and never changes it. The list is `containers.json`; a profile's name
//! is made from its container's id, never from anything the user typed.

use crate::app::{App, UserEvent};
use crate::i18n;
use crate::store::{self, Source, Store, Stored};
use crate::tabs::TabId;
use crate::win::WinId;
use serde::{Deserialize, Deserializer, Serialize};
use std::num::NonZeroU64;
use std::path::Path;
use wry::WebView;

pub const MAX_CONTAINERS: usize = 12;
/// Characters of a container's name.
pub const MAX_NAME: usize = 32;
/// Deleted containers whose data is still to be deleted.
const MAX_PENDING: usize = 64;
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

/// The containers, and the file they are kept in.
#[derive(Default)]
pub struct Containers {
    store: Option<Store<ContainerFile>>,
    file: ContainerFile,
    /// Hidden webviews of deleted containers, kept while their profile's data
    /// is being cleared (`purge`).
    clearing: Vec<(ContainerId, WebView)>,
}

impl Containers {
    /// Reads the list; without one, the starting four.
    pub fn open(dir: Option<&Path>) -> Self {
        let Some(dir) = dir else {
            return Self { file: ContainerFile::starting(false), ..Self::default() };
        };
        let mut store = Store::<ContainerFile>::new(dir);
        let loaded = store.load();
        let file = match loaded.source {
            Source::File | Source::Backup => loaded.value,
            // No list yet, or one that could not be read (then it is still
            // there, or was set aside).
            Source::Default => {
                let path = dir.join(ContainerFile::NAME);
                ContainerFile::starting(path.exists() || store::sibling(&path, ".corrupt").exists())
            }
        };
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
    /// back and is refused for any other. False if nothing changed.
    pub fn rename(&mut self, id: ContainerId, name: &str) -> bool {
        let name = clean_name(name);
        let Some(c) = self.get_mut(id) else { return false };
        if c.name == name || (name.is_none() && !c.is_starting()) {
            return false;
        }
        c.name = name;
        self.save();
        true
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
    /// until its data is deleted. False if there is no such container.
    pub fn remove(&mut self, id: ContainerId) -> bool {
        let Some(i) = self.file.containers.iter().position(|c| c.id == id) else { return false };
        let gone = self.file.containers.remove(i);
        self.file.next = self.file.next.max(id.get().saturating_add(1));
        if gone.used {
            self.file.delete.push(id);
            self.file.delete.truncate(MAX_PENDING);
        }
        self.save();
        true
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

/// Carries out `cmd`. The answer is the status the settings page words; empty
/// for one that needs none.
pub fn on_command(app: &mut App, cmd: ContainerCmd) -> &'static str {
    let status = match cmd {
        ContainerCmd::Add(color, name) => match app.containers.add(color, &name, crate::history::now_secs()) {
            Some(_) => "container-added",
            None => "container-refused",
        },
        ContainerCmd::Rename(id, name) => {
            app.containers.rename(id, &name);
            ""
        }
        ContainerCmd::Recolor(id, color) => {
            app.containers.recolor(id, color);
            ""
        }
        ContainerCmd::Delete(id) if delete(app, id) => "container-deleted",
        ContainerCmd::Delete(_) => "",
    };
    // Every strip draws the names and colours.
    app.mark_all_dirty();
    status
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
/// profile (cookies, site data, sign-ins) is deleted.
pub fn delete(app: &mut App, id: ContainerId) -> bool {
    if !app.containers.remove(id) {
        return false;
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
            app.close_tab(tab, false);
        }
    }
    app.wins.select(current);
    crate::downloads::drop_container(app, id);
    app.closed.forget_container(id);
    purge(app, id);
    true
}

/// Deletes the data of a deleted container. Its profile is deleted only once
/// its cookies and storage are cleared (`cleared`): until both are done the id
/// stays in the file, and the next start tries again.
fn purge(app: &mut App, id: ContainerId) {
    if !app.containers.pending().contains(&id) {
        return;
    }
    let Some(view) = scratch_view(app, id) else {
        log!("a deleted container's data is still there; tried again at the next start");
        return;
    };
    let proxy = app.proxy().clone();
    crate::native::clear_browsing_data(&view, move |ok| {
        let _ = proxy.send_event(UserEvent::ContainerCleared(id, ok));
    });
    app.containers.clearing.push((id, view));
}

/// The answer to `purge`'s clear.
pub fn cleared(app: &mut App, id: ContainerId, ok: bool) {
    let Some(i) = app.containers.clearing.iter().position(|(of, _)| *of == id) else { return };
    let (_, view) = app.containers.clearing.swap_remove(i);
    if ok && crate::native::delete_profile(&view) {
        app.containers.deleted(id);
    } else {
        log!("a deleted container's data is still there; tried again at the next start");
    }
}

/// At start: what a past run could not delete.
pub fn purge_pending(app: &mut App) {
    for id in app.containers.pending() {
        purge(app, id);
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
        assert!(c.remove(a));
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
        assert!(c.rename(id(1), "Home"));
        assert_eq!(c.get(id(1)).map(Container::name), Some("Home"));
        assert!(c.rename(id(1), ""));
        assert_eq!(c.get(id(1)).and_then(|c| c.name.as_deref()), None);
        let mine = c.add(Color::Blue, "Mine", 9).expect("room");
        assert!(!c.rename(mine, "   "));
        assert_eq!(c.get(mine).map(Container::name), Some("Mine"));
        assert!(!c.rename(id(999), "x"));
    }

    #[test]
    fn a_container_never_used_leaves_nothing_to_delete() {
        let mut c = starting();
        assert_eq!(c.used(), vec![]);
        assert!(c.remove(id(2)));
        assert_eq!(c.pending(), vec![]);
        c.mark_used(id(3));
        assert_eq!(c.used(), vec![id(3)]);
        assert!(!c.remove(id(2)), "already gone");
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
