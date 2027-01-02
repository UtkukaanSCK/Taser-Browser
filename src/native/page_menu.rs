//! Puts Taser's entries (`crate::page_menu`) into the menu WebView2 shows for
//! a right click, the Menu key or Shift+F10 in a web page. WebView2's own
//! entries stay, but for "Open link in new window", which opened a tab: those
//! of Taser's take its place. If anything fails the menu shows as it is then.
//!
//! Self-test checks:
//! `page-menu-of-a-link-has-tasers-entries`,
//! `page-menu-of-a-link-keeps-the-engines-but-its-new-window`,
//! `page-menu-opens-a-link-in-a-tab-behind`,
//! `page-menu-opens-a-link-beside-the-page`,
//! `page-menu-of-a-selection-has-the-search-after-copy`,
//! `page-menu-searches-for-the-selection-in-front`,
//! `page-menu-opens-an-image-in-a-tab-behind`,
//! `page-menu-of-a-pinned-tab-has-no-split-view`,
//! `page-menu-opens-a-link-in-a-private-window`,
//! `page-menu-opens-a-link-in-a-new-window`,
//! `page-menu-of-a-script-link-has-no-entry-of-tasers`.

use super::Proxy;
use crate::app::UserEvent;
use crate::page_menu::{Action, Entry, Place, Target, entries};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{ContextMenuRequestedEventHandler, CustomItemSelectedEventHandler, take_pwstr};
use windows::Win32::System::Com::IStream;
use windows::core::{BOOL, HSTRING, Interface, PWSTR};
use wry::{WebView, WebViewExtWindows};

/// WebView2's entries, by the names it gives them in every language.
const ENGINE_LINK_WINDOW: &str = "openLinkInNewWindow";
const ENGINE_COPY: &str = "copy";

pub fn attach_page_menu(view: &WebView, place: Place, proxy: &Proxy) -> windows::core::Result<()> {
    let requests = view.webview().cast::<ICoreWebView2_11>()?;
    let environment = view.environment().cast::<ICoreWebView2Environment9>()?;
    let proxy = proxy.clone();
    let mut token = 0i64;
    // SAFETY: UI thread, owned interfaces, out parameters and handlers
    // (module docs).
    unsafe {
        requests.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                if let Err(e) = add_entries(&args, &environment, place, &proxy) {
                    log!("tab {}: the page's menu lacks Taser's entries: {e}", place.tab);
                }
                #[cfg(feature = "selftest")]
                page_menu_probe::keep_closed(&args)?;
                Ok(())
            })),
            &mut token,
        )
    }
}

fn add_entries(
    args: &ICoreWebView2ContextMenuRequestedEventArgs,
    environment: &ICoreWebView2Environment9,
    place: Place,
    proxy: &Proxy,
) -> windows::core::Result<()> {
    // SAFETY: UI thread (a handler calls this), owned interfaces (module docs).
    let (target, items) = unsafe { (read_target(&args.ContextMenuTarget()?)?, args.MenuItems()?) };
    let (search, top): (Vec<_>, Vec<_>) = entries(&target, place).into_iter().partition(|e| e.action == Action::Search);
    let item = |entry: Entry| menu_item(environment, entry, place, proxy);
    // The search right after "Copy"; with no "Copy", with the others.
    let mut first = Vec::new();
    for entry in search {
        match position(&items, ENGINE_COPY)? {
            // SAFETY: as above; the index is at most the count.
            Some(at) => unsafe { items.InsertValueAtIndex(at + 1, &item(entry)?)? },
            None => first.push(entry),
        }
    }
    let on_link = top.iter().any(|e| e.action == Action::Tab);
    first.splice(0..0, top);
    if first.is_empty() {
        return Ok(());
    }
    let mut at = 0u32;
    for entry in first {
        // SAFETY: as above.
        unsafe { items.InsertValueAtIndex(at, &item(entry)?)? };
        at += 1;
    }
    if on_link && let Some(at) = position(&items, ENGINE_LINK_WINDOW)? {
        // SAFETY: as above; the index is one the collection has.
        unsafe { items.RemoveValueAtIndex(at)? };
    }
    // SAFETY: as above; the empty label outlives the call.
    unsafe {
        let line = environment.CreateContextMenuItem(
            &HSTRING::new(),
            None::<&IStream>,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
        )?;
        items.InsertValueAtIndex(at, &line)
    }
}

fn read_target(target: &ICoreWebView2ContextMenuTarget) -> windows::core::Result<Target> {
    let (mut link, mut source, mut selection, mut editable) = (BOOL(0), BOOL(0), BOOL(0), BOOL(0));
    let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
    let text = |read: &dyn Fn(*mut PWSTR) -> windows::core::Result<()>| {
        let mut value = PWSTR::null();
        read(&mut value).map(|()| take_pwstr(value))
    };
    let mut out = Target::default();
    // SAFETY: UI thread (a handler calls this), owned interface, out
    // parameters that outlive the calls; `take_pwstr` frees each text
    // (module docs).
    unsafe {
        target.HasLinkUri(&mut link)?;
        target.HasSourceUri(&mut source)?;
        target.HasSelection(&mut selection)?;
        target.IsEditable(&mut editable)?;
        target.Kind(&mut kind)?;
        if link.as_bool() {
            out.link = Some(text(&|v| target.LinkUri(v))?);
        }
        #[cfg(feature = "selftest")]
        page_menu_probe::asked_on(format!(
            "link {} source {} ({:?}) selection {} editable {} kind {}",
            link.as_bool(),
            source.as_bool(),
            text(&|v| target.SourceUri(v)),
            selection.as_bool(),
            editable.as_bool(),
            kind.0
        ));
        // (A video or a sound has an address too.)
        let media = [COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_AUDIO, COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_VIDEO];
        if source.as_bool() && !media.contains(&kind) {
            out.image = Some(text(&|v| target.SourceUri(v))?);
        }
        if selection.as_bool() && !editable.as_bool() {
            out.selection = Some(text(&|v| target.SelectionText(v))?);
        }
    }
    Ok(out)
}

/// The menu item of `entry`; choosing it tells the app.
fn menu_item(
    environment: &ICoreWebView2Environment9,
    entry: Entry,
    place: Place,
    proxy: &Proxy,
) -> windows::core::Result<ICoreWebView2ContextMenuItem> {
    let Entry { label, action, url } = entry;
    let proxy = proxy.clone();
    let mut token = 0i64;
    // SAFETY: UI thread (a handler calls this), owned interfaces; the label's
    // HSTRING outlives the call, and the item owns its handler (module docs).
    unsafe {
        let item = environment.CreateContextMenuItem(
            &HSTRING::from(label),
            None::<&IStream>,
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND,
        )?;
        item.add_CustomItemSelected(
            &CustomItemSelectedEventHandler::create(Box::new(move |_, _| {
                let _ = proxy.send_event(UserEvent::PageMenu(place.tab, action, url.clone()));
                Ok(())
            })),
            &mut token,
        )?;
        Ok(item)
    }
}

/// Where WebView2's entry `name` is among `items`.
fn position(items: &ICoreWebView2ContextMenuItemCollection, name: &str) -> windows::core::Result<Option<u32>> {
    let mut count = 0u32;
    // SAFETY: UI thread (a handler calls this), owned interfaces, out
    // parameters that outlive the calls; each index is below the count and
    // `take_pwstr` frees each name (module docs).
    unsafe {
        items.Count(&mut count)?;
        for at in 0..count {
            let mut own = PWSTR::null();
            items.GetValueAtIndex(at)?.Name(&mut own)?;
            if take_pwstr(own) == name {
                return Ok(Some(at));
            }
        }
    }
    Ok(None)
}

/// What the self-test sets and reads. It never lets a page's menu show: one
/// left open would hold the rest of the run.
#[cfg(feature = "selftest")]
pub mod page_menu_probe {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static ASKED_ON: RefCell<String> = const { RefCell::new(String::new()) };
        static CHOOSE: RefCell<Option<String>> = const { RefCell::new(None) };
        /// The last menu's entries: name and label.
        static OFFERED: RefCell<Option<Vec<(String, String)>>> = const { RefCell::new(None) };
    }

    /// Chooses the entry whose label starts with `label` in the next menu, and
    /// forgets the last one.
    pub fn choose(label: Option<&str>) {
        CHOOSE.with(|c| *c.borrow_mut() = label.map(str::to_string));
        OFFERED.with(|o| *o.borrow_mut() = None);
    }

    pub(super) fn asked_on(target: String) {
        ASKED_ON.with(|a| *a.borrow_mut() = target);
    }

    /// What WebView2 said the last menu was asked for on, for a failure's
    /// detail.
    pub fn last_target() -> String {
        ASKED_ON.with(|a| a.borrow().clone())
    }

    /// The names and labels of the menu asked for since `choose`.
    pub fn offered() -> Option<Vec<(String, String)>> {
        OFFERED.with(|o| o.borrow().clone())
    }

    /// Records the menu's entries and, the menu kept closed, selects the one
    /// to choose, as a host that draws its own menu does.
    pub(super) fn keep_closed(args: &ICoreWebView2ContextMenuRequestedEventArgs) -> windows::core::Result<()> {
        let want = CHOOSE.with(|c| c.borrow_mut().take());
        let mut entries = Vec::new();
        let mut count = 0u32;
        // SAFETY: UI thread (a handler calls this), owned interfaces, out
        // parameters that outlive the calls; each index is below the count,
        // and `take_pwstr` frees each text (module docs).
        unsafe {
            args.SetHandled(true)?;
            let items = args.MenuItems()?;
            items.Count(&mut count)?;
            for at in 0..count {
                let item = items.GetValueAtIndex(at)?;
                let (mut name, mut label) = (PWSTR::null(), PWSTR::null());
                item.Name(&mut name)?;
                let name = take_pwstr(name);
                item.Label(&mut label)?;
                let label = take_pwstr(label);
                if want.as_ref().is_some_and(|w| label.starts_with(w.as_str())) {
                    let mut id = 0i32;
                    item.CommandId(&mut id)?;
                    args.SetSelectedCommandId(id)?;
                }
                entries.push((name, label));
            }
        }
        OFFERED.with(|o| *o.borrow_mut() = Some(entries));
        Ok(())
    }
}
