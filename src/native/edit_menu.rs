//! Taser's own menu in its own text boxes: the address bar, and the search and
//! name boxes of the overlay and of the settings page. A right click, the Menu
//! key or Shift+F10 in one offers Cut, Copy, Paste and Select all, and in the
//! address bar "Paste and go". It is WebView2's context menu with every entry
//! replaced by one of Taser's, so it has none of Edge's and it is in Taser's
//! language. Elsewhere on these pages there is no menu (a debug build keeps
//! WebView2's there, for its "Inspect"). Only UI webviews get it: a web page or
//! an extension can neither open it nor read what it does.
//!
//! The editing is the engine's own, asked for over DevTools
//! (`Input.dispatchKeyEvent` with editing commands): Rust never reads the
//! clipboard, and only a choice in the menu makes the engine read it.
//!
//! Self-test checks: `the-address-bars-menu-is-tasers`,
//! `paste-and-go-opens-the-clipboards-address`,
//! `paste-and-go-keeps-a-blocked-address-blocked`,
//! `select-all-selects-the-whole-box`, `no-menu-outside-a-text-box`,
//! `the-history-searchs-menu-has-no-paste-and-go`.

use super::DevTools;
use crate::i18n;
use serde_json::json;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{ContextMenuRequestedEventHandler, CustomItemSelectedEventHandler, take_pwstr};
use windows::Win32::System::Com::IStream;
use windows::core::{BOOL, HSTRING, Interface, PWSTR};
use wry::{WebView, WebViewExtWindows};

/// Which text boxes a UI webview has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boxes {
    /// The address bar, the strip's only text box.
    AddressBar,
    /// Search and name boxes.
    Plain,
}

/// One entry of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Cut,
    Copy,
    Paste,
    PasteAndGo,
    SelectAll,
}

impl Edit {
    /// The entries for `boxes`, in the menu's order.
    fn menu(boxes: Boxes) -> &'static [Edit] {
        match boxes {
            Boxes::AddressBar => &[Edit::Cut, Edit::Copy, Edit::Paste, Edit::PasteAndGo, Edit::SelectAll],
            Boxes::Plain => &[Edit::Cut, Edit::Copy, Edit::Paste, Edit::SelectAll],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Edit::Cut => i18n::t("edit-menu.cut"),
            Edit::Copy => i18n::t("edit-menu.copy"),
            Edit::Paste => i18n::t("edit-menu.paste"),
            Edit::PasteAndGo => i18n::t("edit-menu.paste-and-go"),
            Edit::SelectAll => i18n::t("edit-menu.select-all"),
        }
    }

    /// The name of WebView2's own entry of the same kind, which says whether
    /// it can be done now.
    fn engine_name(self) -> &'static str {
        match self {
            Edit::Cut => "cut",
            Edit::Copy => "copy",
            Edit::Paste | Edit::PasteAndGo => "paste",
            Edit::SelectAll => "selectAll",
        }
    }

    /// The engine's editing commands, run in order on the focused box. "Paste
    /// and go" selects the box first, so that the paste replaces it. A paste
    /// with no text would empty it: the address bar refuses that one, and
    /// then opens nothing (`ui/js/core.js`).
    fn commands(self) -> &'static [&'static str] {
        match self {
            Edit::Cut => &["cut"],
            Edit::Copy => &["copy"],
            Edit::Paste => &["paste"],
            Edit::PasteAndGo => &["selectAll", "paste"],
            Edit::SelectAll => &["selectAll"],
        }
    }
}

/// Whether `edit` can be chosen: as WebView2's own entry of its kind among
/// `engine` (name, enabled), and yes if it has none.
fn enabled(engine: &[(String, bool)], edit: Edit) -> bool {
    engine.iter().find(|(name, _)| name == edit.engine_name()).is_none_or(|(_, on)| *on)
}

/// Gives `view` (a UI webview) the menu, and turns its context menus on. On
/// an error they stay as its builder set them: off, in a release build.
pub fn attach_edit_menu(view: &WebView, boxes: Boxes) -> windows::core::Result<()> {
    let webview = view.webview();
    let requests = webview.cast::<ICoreWebView2_11>()?;
    let environment = view.environment().cast::<ICoreWebView2Environment9>()?;
    let mut token = 0i64;
    // SAFETY: UI thread, owned interfaces, out parameters and handlers
    // (module docs). The handler is there before the menus are turned on.
    unsafe {
        requests.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                // Nothing shows unless what follows says so.
                args.SetHandled(true)?;
                offer(&sender, &args, &environment, boxes).inspect_err(|e| log!("no edit menu: {e}"))
            })),
            &mut token,
        )?;
        webview.Settings()?.SetAreDefaultContextMenusEnabled(true)?;
    }
    Ok(())
}

/// Puts Taser's entries in the menu being asked for, if it was asked for in a
/// text box, and lets it show.
fn offer(
    sender: &ICoreWebView2,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    environment: &ICoreWebView2Environment9,
    boxes: Boxes,
) -> windows::core::Result<()> {
    let mut editable = BOOL(0);
    // SAFETY: UI thread (a handler calls this), owned interfaces, an out
    // parameter that outlives the call (module docs).
    unsafe { args.ContextMenuTarget()?.IsEditable(&mut editable)? };
    if !editable.as_bool() {
        #[cfg(feature = "selftest")]
        probe::offered(false, Vec::new());
        if cfg!(debug_assertions) && !cfg!(feature = "selftest") {
            // SAFETY: as above.
            unsafe { args.SetHandled(false)? };
        }
        return Ok(());
    }
    let shown = fill(sender, args, environment, boxes);
    if shown.is_err() {
        // A text box gets a menu all the same: Taser's as far as it got, or
        // the engine's own. (Outside one it stays shut: the engine's menu
        // there has Back and Reload, for Taser's own pages.)
        // SAFETY: as above.
        unsafe { args.SetHandled(false)? };
    }
    shown
}

/// Replaces the entries of a text box's menu with Taser's and lets it show.
fn fill(
    sender: &ICoreWebView2,
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    environment: &ICoreWebView2Environment9,
    boxes: Boxes,
) -> windows::core::Result<()> {
    // SAFETY: UI thread (a handler calls this), owned interfaces (module docs).
    let items = unsafe { args.MenuItems()? };
    let engine = take_entries(&items)?;
    for (at, &edit) in (0u32..).zip(Edit::menu(boxes)) {
        let on = enabled(&engine, edit);
        // The self-test's clipboard has its text whatever the real one holds.
        #[cfg(feature = "selftest")]
        let on = on || edit.engine_name() == "paste";
        let webview = sender.clone();
        let mut token = 0i64;
        // SAFETY: as above; the label's HSTRING outlives the call, and the
        // item's handler is the item's, which the menu owns.
        unsafe {
            let item = environment.CreateContextMenuItem(
                &HSTRING::from(edit.label()),
                None::<&IStream>,
                COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
            )?;
            item.SetIsEnabled(on)?;
            item.add_CustomItemSelected(
                &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                    run(DevTools::of(webview.clone()), edit);
                    Ok(())
                })),
                &mut token,
            )?;
            items.InsertValueAtIndex(at, &item)?;
        }
    }
    show(args, &items)
}

#[cfg(not(feature = "selftest"))]
fn show(
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    _: &ICoreWebView2ContextMenuItemCollection,
) -> windows::core::Result<()> {
    // SAFETY: UI thread (a handler calls this), owned interface (module docs).
    unsafe { args.SetHandled(false) }
}

/// The self-test never lets the menu show: one left open would hold the rest
/// of the run.
#[cfg(feature = "selftest")]
fn show(
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    items: &ICoreWebView2ContextMenuItemCollection,
) -> windows::core::Result<()> {
    probe::keep_closed(args, items)
}

/// Removes WebView2's entries, and says which there were and which of them
/// were enabled.
fn take_entries(items: &ICoreWebView2ContextMenuItemCollection) -> windows::core::Result<Vec<(String, bool)>> {
    let mut count = 0u32;
    // SAFETY: UI thread (a handler calls this), owned interface, an out
    // parameter that outlives the call (module docs).
    unsafe { items.Count(&mut count)? };
    let mut entries = Vec::new();
    // From the end, so that the indices left stay what they were.
    for at in (0..count).rev() {
        let (mut name, mut on) = (PWSTR::null(), BOOL(0));
        // SAFETY: as above; `at` is below the count the collection gave, and
        // the name is freed by `take_pwstr`.
        unsafe {
            let item = items.GetValueAtIndex(at)?;
            item.Name(&mut name)?;
            let name = take_pwstr(name);
            item.IsEnabled(&mut on)?;
            entries.push((name, on.as_bool()));
            items.RemoveValueAtIndex(at)?;
        }
    }
    Ok(entries)
}

/// Does `edit` in the focused box of `tools`' page.
fn run(tools: DevTools, edit: Edit) {
    let after = tools.clone();
    dispatch(&tools, edit.commands(), move |reply| {
        if reply.is_none() {
            log!("the edit menu could not {edit:?}");
        } else if edit == Edit::PasteAndGo {
            // What Enter does with the box: `navigate:`, as if typed.
            after.call("Runtime.evaluate", r#"{"expression":"xb.go()"}"#, |_| {});
        }
    });
}

/// The key event that carries editing `commands` and no key.
fn command_event(commands: &[&str]) -> String {
    json!({ "type": "rawKeyDown", "commands": commands }).to_string()
}

#[cfg(not(feature = "selftest"))]
fn dispatch(tools: &DevTools, commands: &[&str], done: impl FnOnce(Option<String>) + 'static) {
    tools.call("Input.dispatchKeyEvent", &command_event(commands), done);
}

/// The self-test never reads the real clipboard: in the place of "paste" goes
/// the text the test set.
#[cfg(feature = "selftest")]
fn dispatch(tools: &DevTools, commands: &[&str], done: impl FnOnce(Option<String>) + 'static) {
    if probe::take_real_paste() {
        return real_paste(tools, commands, done);
    }
    let Some(before) = commands.strip_suffix(&["paste"]) else {
        return tools.call("Input.dispatchKeyEvent", &command_event(commands), done);
    };
    let after = tools.clone();
    tools.call("Input.dispatchKeyEvent", &command_event(before), move |reply| match reply {
        Some(_) => after.call("Input.insertText", &json!({ "text": probe::clipboard() }).to_string(), done),
        None => done(None),
    });
}

/// The engine's own commands, "paste" included, for the one step that runs
/// them. The page first takes its next paste for itself, so nothing of the
/// real clipboard is read or put anywhere, and nothing is ever written to it.
/// Without that listener nothing is sent.
#[cfg(feature = "selftest")]
fn real_paste(tools: &DevTools, commands: &[&str], done: impl FnOnce(Option<String>) + 'static) {
    let event = command_event(commands);
    let after = tools.clone();
    let guard = json!({ "expression": probe::TAKE_NEXT_PASTE_JS, "returnByValue": true }).to_string();
    tools.call("Runtime.evaluate", &guard, move |reply| {
        if reply.is_some_and(|r| r.contains(r#""value":"armed""#)) {
            after.call("Input.dispatchKeyEvent", &event, done);
        } else {
            done(None);
        }
    });
}

/// What the self-test sets and reads: the text "paste" puts in, the entry to
/// choose in the next menu, and what the last menu offered.
#[cfg(feature = "selftest")]
pub mod probe {
    use super::{Edit, take_pwstr};
    use std::cell::{Cell, RefCell};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2ContextMenuItemCollection, ICoreWebView2ContextMenuRequestedEventArgs,
    };
    use windows::core::PWSTR;

    /// The last menu asked for.
    #[derive(Debug)]
    pub struct Offered {
        /// It was asked for in a text box.
        pub editable: bool,
        /// Its entries' labels, as the menu has them.
        pub entries: Vec<String>,
    }

    thread_local! {
        static CLIPBOARD: RefCell<String> = const { RefCell::new(String::new()) };
        static CHOOSE: Cell<Option<Edit>> = const { Cell::new(None) };
        static REAL_PASTE: Cell<bool> = const { Cell::new(false) };
        static OFFERED: RefCell<Option<Offered>> = const { RefCell::new(None) };
    }

    pub fn set_clipboard(text: &str) {
        CLIPBOARD.with(|c| *c.borrow_mut() = text.to_string());
    }

    pub(super) fn clipboard() -> String {
        CLIPBOARD.with(|c| c.borrow().clone())
    }

    /// Takes the page's next paste before anything else sees it, keeping in
    /// `window.xbPastes` what the box held then.
    pub(super) const TAKE_NEXT_PASTE_JS: &str = "(() => { window.xbPastes = []; \
        window.addEventListener('paste', (e) => { e.preventDefault(); e.stopImmediatePropagation(); \
        window.xbPastes.push(e.target.value); }, { capture: true, once: true }); return 'armed'; })()";

    /// Has the next "paste" be the engine's own (`real_paste`).
    pub fn real_paste_next() {
        REAL_PASTE.with(|r| r.set(true));
    }

    pub(super) fn take_real_paste() -> bool {
        REAL_PASTE.with(|r| r.replace(false))
    }

    /// Chooses `edit` in the next menu asked for.
    pub fn choose(edit: Option<Edit>) {
        CHOOSE.with(|c| c.set(edit));
    }

    /// A menu was asked for since `take_offered`.
    pub fn asked() -> bool {
        OFFERED.with(|o| o.borrow().is_some())
    }

    /// What the menus asked for since the last call offered: the last one's.
    pub fn take_offered() -> Option<Offered> {
        OFFERED.with(|o| o.borrow_mut().take())
    }

    pub(super) fn offered(editable: bool, entries: Vec<String>) {
        OFFERED.with(|o| *o.borrow_mut() = Some(Offered { editable, entries }));
    }

    /// Records the menu's entries and, the menu kept closed, selects the one
    /// to choose, as a host that draws its own menu does.
    pub(super) fn keep_closed(
        args: &ICoreWebView2ContextMenuRequestedEventArgs,
        items: &ICoreWebView2ContextMenuItemCollection,
    ) -> windows::core::Result<()> {
        let want = CHOOSE.with(Cell::take).map(Edit::label);
        let mut entries = Vec::new();
        let mut count = 0u32;
        // SAFETY: UI thread (a handler calls this), owned interfaces, out
        // parameters that outlive the calls; each index is below the count,
        // and each label is freed by `take_pwstr` (module docs).
        unsafe {
            items.Count(&mut count)?;
            for at in 0..count {
                let item = items.GetValueAtIndex(at)?;
                let mut label = PWSTR::null();
                item.Label(&mut label)?;
                let label = take_pwstr(label);
                if want == Some(label.as_str()) {
                    let mut id = 0i32;
                    item.CommandId(&mut id)?;
                    args.SetSelectedCommandId(id)?;
                }
                entries.push(label);
            }
        }
        offered(true, entries);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_address_bar_has_paste_and_go() {
        assert_eq!(
            Edit::menu(Boxes::AddressBar),
            [Edit::Cut, Edit::Copy, Edit::Paste, Edit::PasteAndGo, Edit::SelectAll]
        );
        assert_eq!(Edit::menu(Boxes::Plain), [Edit::Cut, Edit::Copy, Edit::Paste, Edit::SelectAll]);
    }

    #[test]
    fn an_entry_is_as_enabled_as_the_engines_own() {
        let engine = [("cut".to_string(), false), ("paste".to_string(), false), ("selectAll".to_string(), true)];
        assert!(!enabled(&engine, Edit::Cut));
        assert!(!enabled(&engine, Edit::Paste));
        assert!(!enabled(&engine, Edit::PasteAndGo));
        assert!(enabled(&engine, Edit::SelectAll));
        // No entry of its own to go by.
        assert!(enabled(&engine, Edit::Copy));
    }

    #[test]
    fn paste_and_go_pastes_over_the_whole_box() {
        assert_eq!(Edit::PasteAndGo.commands(), ["selectAll", "paste"]);
        assert_eq!(command_event(Edit::Copy.commands()), r#"{"commands":["copy"],"type":"rawKeyDown"}"#);
    }
}
