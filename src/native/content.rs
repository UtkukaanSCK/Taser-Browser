//! Content-tab hooks: the page gets no host bridge, and its URL, history,
//! loading, popup and close events are forwarded to the app.

use super::Proxy;
use crate::tabs::TabId;
use std::time::{Duration, Instant};
use wry::WebView;

/// A middle press this recent before a new-window request counts as the
/// middle click that asked for it. Chromium opens a middle-clicked link on
/// button *up*, so the button state itself is already gone by then.
pub const MIDDLE_CLICK_WINDOW: Duration = Duration::from_secs(2);

/// Whether a page's (user-initiated) new-window request opens as a
/// background tab: Ctrl+click or middle click, as in Chrome; adding Shift
/// opens it in front. `last_press` is the last mouse button pressed over the
/// page (`true` = middle) and when.
pub fn opens_in_background(ctrl: bool, shift: bool, last_press: Option<(bool, Instant)>, now: Instant) -> bool {
    let middle = matches!(last_press, Some((true, at)) if now.saturating_duration_since(at) < MIDDLE_CLICK_WINDOW);
    !shift && (ctrl || middle)
}

/// A page's request for a new window (`window.open`, `target=_blank`) that
/// WebView2 holds open until the app has made the tab's webview and handed it
/// over (`adopt`). A webview WebView2 is handed this way is the window the
/// page asked for: the page gets it back from `window.open`, and the new page
/// has `window.opener`, so `postMessage` and `close()` work between them (a
/// sign-in pop-up needs all three). Without it the request is refused and
/// the page gets `null`.
///
/// Only a number: the interfaces stay in a list of the UI thread (`imp::hold`),
/// so the event that carries a ticket stays `Send`. Dropping a ticket that was
/// not adopted refuses the request, so no path (a tab that closed meanwhile,
/// a webview that could not be made) leaves the page waiting.
#[derive(Debug)]
pub struct NewWindowTicket(u64, std::thread::ThreadId);

impl NewWindowTicket {
    /// Hands `view` to the page as the window it asked for. False when WebView2
    /// would not take it (the page then gets `null`, as for a refusal).
    pub fn adopt(self, view: &WebView) -> bool {
        imp::hand_over(self.0, view)
    }
}

impl Drop for NewWindowTicket {
    fn drop(&mut self) {
        // The list the request waits in is the UI thread's: a ticket dropped
        // elsewhere would leave the page waiting.
        debug_assert_eq!(std::thread::current().id(), self.1, "a new-window ticket is dropped on the UI thread");
        imp::release(self.0);
    }
}

/// Most requests held at once. A page that asks faster than the app answers
/// (an event each, in order) gets `null` for the rest, and a tab with no link
/// to it.
const HELD_MAX: usize = 8;

/// Self-test only: the most requests held at once (`usize::MAX`: `HELD_MAX`).
#[cfg(feature = "selftest")]
static HELD_MAX_OVERRIDE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

/// Self-test only: holds at most `max` requests (`None`: `HELD_MAX`), to see
/// what a request does that cannot be held.
#[cfg(feature = "selftest")]
pub fn override_held_max(max: Option<usize>) {
    HELD_MAX_OVERRIDE.store(max.unwrap_or(usize::MAX), std::sync::atomic::Ordering::Relaxed);
}

fn held_max() -> usize {
    #[cfg(feature = "selftest")]
    return HELD_MAX.min(HELD_MAX_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed));
    #[cfg(not(feature = "selftest"))]
    HELD_MAX
}

/// Self-test only: the app drops the ticket of the next request as it would
/// for an opener that closed while the request waited.
#[cfg(feature = "selftest")]
static REFUSE_NEXT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "selftest")]
pub fn refuse_next_window() {
    REFUSE_NEXT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Self-test only: whether `refuse_next_window` was asked for (and now not).
#[cfg(feature = "selftest")]
pub fn take_refuse_next_window() -> bool {
    REFUSE_NEXT.swap(false, std::sync::atomic::Ordering::Relaxed)
}

/// Self-test only: what the new-window handler takes as Ctrl's state instead
/// of asking Windows (0 = ask Windows, 1 = up, 2 = down). The thread's key
/// state the test could set is shared with WebView2's input queue, and real
/// input or a foreground change puts it back to the real (up) state.
#[cfg(feature = "selftest")]
static CTRL_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Self-test only: fixes Ctrl's state for the new-window handler
/// (`None` = ask Windows again).
#[cfg(feature = "selftest")]
pub fn override_ctrl(down: Option<bool>) {
    let value = match down {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    CTRL_OVERRIDE.store(value, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(feature = "selftest")]
fn ctrl_override() -> Option<bool> {
    match CTRL_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::{PageEvent, UserEvent};
    use crate::native::attach_process_failed;
    use crate::url::{BLANK, is_tab_url};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VK_CONTROL, VK_SHIFT};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_NCDESTROY, WM_PARENTNOTIFY, WM_POINTERDOWN, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
    };
    use windows::core::{BOOL, Interface, PWSTR};
    use wry::WebViewExtWindows;

    /// What is kept of the presses a webview's host window hears of.
    struct Watch {
        /// The last mouse button pressed over the page (`true` = middle), and
        /// when.
        last: Cell<Option<(bool, Instant)>>,
        /// Told of every press: a mouse button, a touch or a pen. It runs
        /// inside the window procedure, so it may only post.
        pressed: Box<dyn Fn()>,
    }

    const PRESS_SUBCLASS_ID: usize = 0x5842_5052; // "XBPR"

    /// wry's per-webview host window; the page's own windows are its children.
    fn host(view: &WebView) -> Option<HWND> {
        let mut hwnd = HWND::default();
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe { view.controller().ParentWindow(&mut hwnd).ok()? };
        (!hwnd.is_invalid()).then_some(hwnd)
    }

    /// Button presses on a child window reach every ancestor as
    /// WM_PARENTNOTIFY (the page's windows live in the WebView2 browser
    /// process; the message still arrives here). A touch or a pen is
    /// announced the same way, as WM_POINTERDOWN, with no button. Only which
    /// button and when is kept, nothing about the page.
    ///
    /// # Safety
    ///
    /// Only Windows calls it, as the subclass `watch_window` installed:
    /// `data` is then the `Rc<Watch>` that `Rc::into_raw` gave, and the
    /// call comes on the window's thread, the one that holds the `Rc`'s
    /// other references.
    unsafe extern "system" fn press_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        data: usize,
    ) -> LRESULT {
        match msg {
            WM_PARENTNOTIFY => {
                // SAFETY: until WM_NCDESTROY, `data` holds a strong
                // reference (the contract above), so it points at a live
                // Watch; used on this thread only.
                let watch = unsafe { &*(data as *const Watch) };
                // The low word; for a pointer the high word is its id.
                let event = (wparam.0 & 0xFFFF) as u32;
                let middle = match event {
                    WM_MBUTTONDOWN => Some(true),
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_XBUTTONDOWN => Some(false),
                    _ => None,
                };
                if let Some(middle) = middle {
                    watch.last.set(Some((middle, Instant::now())));
                }
                if middle.is_some() || event == WM_POINTERDOWN {
                    (watch.pressed)();
                }
            }
            WM_NCDESTROY => {
                // SAFETY: the window's last message: the subclass comes off
                // first, so no later call sees `data`, then the reference
                // `watch_window` gave it is taken back, once.
                unsafe {
                    let _ = RemoveWindowSubclass(hwnd, Some(press_proc), id);
                    drop(Rc::from_raw(data as *const Watch));
                }
            }
            _ => {}
        }
        // SAFETY: this call's own arguments, passed on to the next
        // procedure in the window's chain.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// Reports each press in the view of tab `tab` as
    /// `UserEvent::ViewPressed`, which is what makes the other side of a
    /// split view the active tab (the keyboard merely going there does not).
    /// For a view that is not a content tab's (settings, reader); a content
    /// tab's is watched by `attach_content_events`.
    pub fn attach_presses(view: &WebView, tab: TabId, proxy: &Proxy) {
        watch_presses(view, tab, proxy);
    }

    /// Starts watching button presses over the tab's page. Without it (no
    /// host window, or no subclass) middle-clicked links simply open in front
    /// and a press does not make its side of a split view the active one.
    fn watch_presses(view: &WebView, tab: TabId, proxy: &Proxy) -> Rc<Watch> {
        let p = proxy.clone();
        let pressed = Box::new(move || {
            // Fails only when the loop is gone, and then nothing is to do.
            let _ = p.send_event(UserEvent::ViewPressed(tab));
        });
        let Some(hwnd) = host(view) else {
            log!("tab {tab}: presses in its view are not seen: it has no host window");
            return Rc::new(Watch { last: Cell::new(None), pressed });
        };
        let watch = watch_window(hwnd, pressed);
        if Rc::strong_count(&watch) < 2 {
            log!("tab {tab}: presses in its view are not seen: the window was not subclassed");
        }
        #[cfg(feature = "selftest")]
        WATCHED.with_borrow_mut(|w| {
            w.retain(|(_, l)| l.strong_count() > 0);
            w.push((hwnd.0 as isize, Rc::downgrade(&watch)));
        });
        watch
    }

    /// Watches the presses `hwnd` hears of until it is destroyed. The
    /// subclass holds one reference to the record and gives it back on
    /// WM_NCDESTROY. A window of another thread is not watched: its
    /// procedure would run there, and the record is not `Send`. Once per
    /// window: a second call would replace the first record, whose
    /// reference would then never be given back.
    fn watch_window(hwnd: HWND, pressed: Box<dyn Fn()>) -> Rc<Watch> {
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        let watch = Rc::new(Watch { last: Cell::new(None), pressed });
        // SAFETY: both only read; no process id is asked for. A handle that
        // is no window gives thread 0, never this thread's id.
        if unsafe { GetWindowThreadProcessId(hwnd, None) != GetCurrentThreadId() } {
            return watch;
        }
        let data = Rc::into_raw(watch.clone());
        // SAFETY: `press_proc`'s contract: `data` is the `Rc::into_raw` just
        // above, and `hwnd` is this thread's (checked above), so the
        // subclass runs here, where the record's other references are.
        let set = unsafe { SetWindowSubclass(hwnd, Some(press_proc), PRESS_SUBCLASS_ID, data as usize) };
        if !set.as_bool() {
            // SAFETY: not installed, so the reference is still ours, given
            // back once.
            drop(unsafe { Rc::from_raw(data) });
        }
        watch
    }

    /// Self-test only. Sends the host window the WM_PARENTNOTIFY a real press
    /// over the page would cause (CDP input reaches the renderer directly and
    /// causes none), then reads back what the press subclass recorded:
    /// Some(middle) when it recorded a press within the last second.
    #[cfg(feature = "selftest")]
    pub fn simulate_press(view: &WebView, middle: bool) -> Option<bool> {
        use windows::Win32::UI::WindowsAndMessaging::SendMessageW;
        let hwnd = host(view)?;
        let button = if middle { WM_MBUTTONDOWN } else { WM_LBUTTONDOWN };
        // SAFETY: a message with plain numbers for arguments, to this
        // thread's host window, handled at once by `press_proc`.
        unsafe { SendMessageW(hwnd, WM_PARENTNOTIFY, Some(WPARAM(button as usize)), Some(LPARAM(0))) };
        let watch =
            WATCHED.with_borrow(|w| w.iter().find(|(h, _)| *h == hwnd.0 as isize).and_then(|(_, l)| l.upgrade()))?;
        watch.last.get().filter(|(_, at)| at.elapsed() < Duration::from_secs(1)).map(|(m, _)| m)
    }

    // Self-test only: the press record of each watched host window, to read
    // back what the subclass recorded (GetWindowSubclass is not exported by
    // name from the comctl32 the app loads).
    #[cfg(feature = "selftest")]
    thread_local! {
        static WATCHED: std::cell::RefCell<Vec<(isize, std::rc::Weak<Watch>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Self-test only: every window under the host, as (class name, has
    /// WS_EX_NOPARENTNOTIFY itself, it or an ancestor below the host has it).
    /// Logged, not checked: which windows Chromium keeps there changes with
    /// the page's visibility (a hidden page's legacy input window,
    /// Chrome_RenderWidgetHostHWND, is moved to Chromium's hidden window).
    #[cfg(feature = "selftest")]
    pub fn parent_notify_probe(view: &WebView) -> Vec<(String, bool, bool)> {
        use windows::Win32::UI::WindowsAndMessaging::{
            EnumChildWindows, GWL_EXSTYLE, GetClassNameW, GetParent, GetWindowLongPtrW, WS_EX_NOPARENTNOTIFY,
        };
        let quiet = |hwnd: HWND| {
            // SAFETY: reads a style; a stale handle gives 0.
            let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
            style as u32 & WS_EX_NOPARENTNOTIFY.0 != 0
        };
        /// # Safety
        ///
        /// `data` is a `*mut Vec<HWND>` no one else uses during the call, as
        /// the EnumChildWindows below passes it.
        unsafe extern "system" fn each(hwnd: HWND, data: LPARAM) -> BOOL {
            // SAFETY: the function's contract.
            unsafe { (*(data.0 as *mut Vec<HWND>)).push(hwnd) };
            BOOL(1)
        }
        let Some(top) = host(view) else { return Vec::new() };
        let mut all: Vec<HWND> = Vec::new();
        // SAFETY: `each`'s contract: EnumChildWindows calls it only before
        // it returns, while `all` is borrowed for nothing else.
        unsafe {
            let _ = EnumChildWindows(Some(top), Some(each), LPARAM(&mut all as *mut _ as isize));
        }
        all.into_iter()
            .map(|hwnd| {
                let mut name = [0u16; 128];
                // SAFETY: writes at most the slice's length (128), passed
                // with it.
                let n = unsafe { GetClassNameW(hwnd, &mut name) } as usize;
                let class = String::from_utf16_lossy(&name[..n.min(name.len())]);
                let mut path = false;
                let mut w = hwnd;
                while w != top && !w.is_invalid() {
                    path |= quiet(w);
                    // SAFETY: reads the window tree; a stale handle fails.
                    w = unsafe { GetParent(w) }.unwrap_or_default();
                }
                (class, quiet(hwnd), path)
            })
            .collect()
    }

    /// Self-test only: the window a real press in the middle of the page
    /// lands on, found as the system finds it (hidden and disabled windows
    /// let the press through), as (class name, it or a window between it and
    /// the host has WS_EX_NOPARENTNOTIFY, so the host would never hear of
    /// the press). None when the press would land on the host itself.
    #[cfg(feature = "selftest")]
    pub fn press_target_probe(view: &WebView) -> Option<(String, bool)> {
        use windows::Win32::Foundation::{POINT, RECT};
        use windows::Win32::Graphics::Gdi::MapWindowPoints;
        use windows::Win32::UI::WindowsAndMessaging::{
            CWP_SKIPDISABLED, CWP_SKIPINVISIBLE, ChildWindowFromPointEx, GWL_EXSTYLE, GetClassNameW, GetClientRect,
            GetParent, GetWindowLongPtrW, WS_EX_NOPARENTNOTIFY,
        };
        let top = host(view)?;
        let mut rc = RECT::default();
        // SAFETY: `rc` is a RECT local, the out parameter it writes.
        unsafe { GetClientRect(top, &mut rc).ok()? };
        let mut pt = [POINT { x: rc.right / 2, y: rc.bottom / 2 }];
        let mut target = top;
        // Chromium's tree under the host is a few levels deep.
        for _ in 0..16 {
            // SAFETY: handle and point by value; a stale handle fails.
            let child = unsafe { ChildWindowFromPointEx(target, pt[0], CWP_SKIPINVISIBLE | CWP_SKIPDISABLED) };
            if child.is_invalid() || child == target {
                break;
            }
            // SAFETY: maps the points of `pt` in place, as many as its
            // length, which the slice passes.
            unsafe { MapWindowPoints(Some(target), Some(child), &mut pt) };
            target = child;
        }
        if target == top {
            return None;
        }
        let mut name = [0u16; 128];
        // SAFETY: writes at most the slice's length (128), passed with it.
        let n = unsafe { GetClassNameW(target, &mut name) } as usize;
        let mut quiet = false;
        let mut w = target;
        while w != top && !w.is_invalid() {
            // SAFETY: reads a style; a stale handle gives 0.
            quiet |= unsafe { GetWindowLongPtrW(w, GWL_EXSTYLE) } as u32 & WS_EX_NOPARENTNOTIFY.0 != 0;
            // SAFETY: reads the window tree; a stale handle fails.
            w = unsafe { GetParent(w) }.unwrap_or_default();
        }
        Some((String::from_utf16_lossy(&name[..n.min(name.len())]), quiet))
    }

    /// A new-window request WebView2 waits on: its arguments and the deferral
    /// that keeps the page's `window.open` from returning.
    struct Held {
        id: u64,
        args: ICoreWebView2NewWindowRequestedEventArgs,
        deferral: ICoreWebView2Deferral,
    }

    thread_local! {
        /// Only the UI thread uses these: the arguments are COM objects of its
        /// apartment, which is why a `NewWindowTicket` holds only the number.
        static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
        static LAST_ID: Cell<u64> = const { Cell::new(0) };
    }

    /// Holds the request `args` (the page waits) and gives the ticket for it.
    /// None when it cannot be held (no deferral, or `HELD_MAX` waiting): the
    /// page then gets `null` from `window.open`, and the app opens the address
    /// as a tab with no link to the page.
    fn hold(args: &ICoreWebView2NewWindowRequestedEventArgs) -> Option<NewWindowTicket> {
        HELD.with_borrow_mut(|held| {
            if held.len() >= held_max() {
                return None;
            }
            // SAFETY: UI thread, owned interfaces (module docs): a handler's
            // argument, in its call.
            let deferral = unsafe { args.GetDeferral() }.ok()?;
            let id = LAST_ID.get() + 1;
            LAST_ID.set(id);
            held.push(Held { id, args: args.clone(), deferral });
            Some(NewWindowTicket(id, std::thread::current().id()))
        })
    }

    fn take_held(id: u64) -> Option<Held> {
        HELD.with_borrow_mut(|held| held.iter().position(|h| h.id == id).map(|i| held.remove(i)))
    }

    /// Lets the page's `window.open` return `null`: no window. (`Handled` is
    /// set already by wry's handler, which runs first and refuses every
    /// request; it is set again here so this never depends on that.) Nothing
    /// to do for a ticket that was handed over, or one dropped on another
    /// thread (`hold`'s list is this thread's).
    pub(super) fn release(id: u64) {
        let Some(held) = take_held(id) else { return };
        // SAFETY: UI thread, owned interfaces (module docs). A failure leaves
        // nothing to do: the deferral is all that is waited on.
        unsafe {
            let _ = held.args.SetHandled(true);
            let _ = held.deferral.Complete();
        }
    }

    /// Gives the page `view`'s webview as its new window, and lets it go on.
    /// The webview must come from this app's environment and profile (a
    /// private tab's from the private one) and not have navigated yet: the
    /// address the page asked for loads in it from here on.
    pub(super) fn hand_over(id: u64, view: &WebView) -> bool {
        let Some(held) = take_held(id) else { return false };
        // SAFETY: UI thread, owned interfaces (module docs): `view` is a
        // `&WebView` of this thread, so its webview is this thread's too.
        let set = unsafe {
            let set = held.args.SetHandled(true).and_then(|()| held.args.SetNewWindow(&view.webview()));
            // Always: a page must not wait on a window that was not given.
            let _ = held.deferral.Complete();
            set
        };
        if let Err(e) = &set {
            log!("new window: WebView2 did not take the tab's webview: {e}");
        }
        set.is_ok()
    }

    fn source(wv: &ICoreWebView2) -> Option<String> {
        let mut uri = PWSTR::null();
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe { wv.Source(&mut uri).ok()? };
        Some(take_pwstr(uri))
    }

    /// Content pages get no host bridge at all: no `chrome.webview.postMessage`
    /// and no host objects. Nor WebView2's own (Edge-branded) error page: a
    /// failed load gets Taser's (`attach_error_page`). Call before the
    /// first navigation.
    pub fn harden_content(view: &WebView) -> windows::core::Result<()> {
        // SAFETY: UI thread, owned interfaces (module docs); plain booleans.
        unsafe {
            let settings = view.webview().Settings()?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            // Self-test builds only: SmartScreen's reputation check would
            // contact Microsoft with the test's files. The steps look at
            // Taser's own decision about the flyout, not at SmartScreen's
            // verdict, so the check is off there (never in a release build,
            // where `BROWSER_ARGS` and the defaults keep SmartScreen on).
            #[cfg(feature = "selftest")]
            if let Ok(settings) = windows::core::Interface::cast::<ICoreWebView2Settings8>(&settings) {
                let _ = settings.SetIsReputationCheckingRequired(false);
            }
        }
        Ok(())
    }

    /// `(IsWebMessageEnabled, AreHostObjectsAllowed)` as WebView2 has them
    /// for `view`: what `harden_content` turned off. (A disabled
    /// `postMessage` still exists and does not throw; it posts nothing.)
    #[cfg(feature = "selftest")]
    pub fn host_bridge(view: &WebView) -> Option<(bool, bool)> {
        let (mut messages, mut objects) = (BOOL(0), BOOL(0));
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        unsafe {
            let settings = view.webview().Settings().ok()?;
            settings.IsWebMessageEnabled(&mut messages).ok()?;
            settings.AreHostObjectsAllowed(&mut objects).ok()?;
        }
        Some((messages.as_bool(), objects.as_bool()))
    }

    fn nav_uri(args: &ICoreWebView2NavigationStartingEventArgs) -> windows::core::Result<String> {
        let mut uri = PWSTR::null();
        // SAFETY: a handler's argument, used during its call; out
        // parameters (module docs).
        unsafe { args.Uri(&mut uri)? };
        Ok(take_pwstr(uri))
    }

    /// URL, history, loading, popup, close and crash events of one content tab.
    pub fn attach_content_events(view: &WebView, tab: TabId, proxy: &Proxy) -> windows::core::Result<()> {
        let wv = view.webview();
        let mut token = 0i64;
        attach_process_failed(view, crate::win::Origin::Tab(tab), proxy)?;
        crate::native::attach_policy(view, tab, proxy)?;
        if let Err(e) = crate::native::attach_error_page(view, tab) {
            log!("tab {tab}: no error page: {e}");
        }
        // Icons and the sound mark are extras: a tab without them still works.
        if let Err(e) = crate::native::attach_favicon(view, tab, proxy) {
            log!("tab {tab}: no favicon events: {e}");
        }
        if let Err(e) = crate::native::attach_audio(view, tab, proxy) {
            log!("tab {tab}: no audio events: {e}");
        }
        // Zoom and page fullscreen too: without them the page just cannot
        // zoom, or fills only its own area in fullscreen.
        if let Err(e) = crate::native::attach_zoom(view, tab, proxy) {
            log!("tab {tab}: no zoom events: {e}");
        }
        if let Err(e) = crate::native::attach_fullscreen(view, tab, proxy) {
            log!("tab {tab}: no fullscreen events: {e}");
        }
        let presses = watch_presses(view, tab, proxy);
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs); GetKeyState and GetAsyncKeyState only read key
        // states.
        unsafe {
            // Fires for new documents *and* same-document changes (pushState,
            // #fragment), which NavigationStarting/Completed do not report.
            let p = proxy.clone();
            wv.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |wv, args| {
                    if let Some(url) = wv.as_ref().and_then(source) {
                        let _ = p.send_event(UserEvent::Page(tab, PageEvent::Url(url)));
                    }
                    let mut new_doc = BOOL(0);
                    if let Some(args) = args {
                        args.IsNewDocument(&mut new_doc)?;
                    }
                    if new_doc.as_bool() {
                        let _ = p.send_event(UserEvent::Page(tab, PageEvent::NewDocument));
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            let p = proxy.clone();
            wv.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |wv, _| {
                    if let Some(wv) = wv {
                        let (mut back, mut fwd) = (BOOL(0), BOOL(0));
                        let _ = wv.CanGoBack(&mut back);
                        let _ = wv.CanGoForward(&mut fwd);
                        let ev = PageEvent::History { back: back.as_bool(), forward: fwd.as_bool() };
                        let _ = p.send_event(UserEvent::Page(tab, ev));
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            // Host xb.ui is the UI's origin; in a content tab it would be a
            // real network request in the profile the UI shares. Never load it,
            // neither as the page nor in a frame.
            let p = proxy.clone();
            wv.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |wv, args| {
                    // Who started it decides whether the visit counts toward
                    // the address's frequency (see `history`). Sent first, so
                    // a navigation refused below still uses up the address
                    // bar's "the user asked" mark.
                    if let Some(args) = &args {
                        let (mut user, mut nav) = (BOOL(0), 0u64);
                        let _ = args.IsUserInitiated(&mut user);
                        let _ = args.NavigationId(&mut nav);
                        let _ = p.send_event(UserEvent::Page(tab, PageEvent::Navigating { nav, user: user.as_bool() }));
                    }
                    // An address that cannot be read is refused like one
                    // that may not be loaded.
                    // Nor an extension's page unless it is enabled (`ext_ui`).
                    if let Some(args) = &args
                        && nav_uri(args).map_or(true, |uri| {
                            crate::policy::refuses_navigation(&uri) || crate::ext_ui::refuses_extension_url(&uri)
                        })
                    {
                        args.SetCancel(true)?;
                        // The address bar may already show the refused URL,
                        // and the tab a spinner (NavigationCompleted may never
                        // come for a navigation cancelled here).
                        if let Some(url) = wv.as_ref().and_then(source) {
                            let _ = p.send_event(UserEvent::Page(tab, PageEvent::Url(url)));
                        }
                        let _ = p.send_event(UserEvent::Page(tab, PageEvent::Loading(false)));
                        return Ok(());
                    }
                    // A jump to a #fragment of the same page loads nothing:
                    // no spinner, and the popups stay open (`Loading(true)`
                    // closes them as a real navigation would). Nor does the
                    // Web Store sentinel, which the policy handler always
                    // cancels: the question it may open must stay open.
                    let same_page = args.as_ref().and_then(|a| nav_uri(a).ok()).is_some_and(|to| {
                        crate::cws::is_sentinel(&to)
                            || wv.as_ref().and_then(source).is_some_and(|from| crate::url::same_document(&from, &to))
                    });
                    if same_page {
                        return Ok(());
                    }
                    // HTTPS-only and tracking parameters (`privacy`): this
                    // navigation stops and the app loads the address meant.
                    if let Some(args) = &args
                        && let Ok(uri) = nav_uri(args)
                    {
                        let mut redirected = BOOL(0);
                        let _ = args.IsRedirected(&mut redirected);
                        // (Unknown on an older runtime: taken as a new page.)
                        let mut kind = COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT;
                        if let Ok(a3) = args.cast::<ICoreWebView2NavigationStartingEventArgs3>() {
                            let _ = a3.NavigationKind(&mut kind);
                        }
                        let from = wv.as_ref().and_then(source).unwrap_or_default();
                        let nav = crate::privacy::Nav {
                            uri: &uri,
                            redirected: redirected.as_bool(),
                            new_document: kind == COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT,
                            source: &from,
                        };
                        match crate::privacy::on_start(tab, nav) {
                            crate::privacy::Start::Go => {}
                            crate::privacy::Start::Load(url) => {
                                args.SetCancel(true)?;
                                let mut id = 0u64;
                                let _ = args.NavigationId(&mut id);
                                let _ = p.send_event(UserEvent::Page(tab, PageEvent::Rewrite { url, nav: id }));
                                return Ok(());
                            }
                            crate::privacy::Start::Refuse => {
                                args.SetCancel(true)?;
                                let _ = p.send_event(UserEvent::Page(tab, PageEvent::Url(from)));
                                let _ = p.send_event(UserEvent::Page(tab, PageEvent::Loading(false)));
                                return Ok(());
                            }
                        }
                    }
                    let _ = p.send_event(UserEvent::Page(tab, PageEvent::Loading(true)));
                    Ok(())
                })),
                &mut token,
            )?;
            wv.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    // Nor local files (`policy::refuses_navigation`), nor
                    // pages of an extension that is not enabled (`ext_ui`).
                    if let Some(args) = args
                        && nav_uri(&args).map_or(true, |uri| {
                            crate::policy::refuses_navigation(&uri) || crate::ext_ui::refuses_extension_url(&uri)
                        })
                    {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;

            // `window.close()` closes the tab through the app. wry's own
            // handler (registered first) has already destroyed the tab's host
            // window; dropping the view then only fails to destroy it again.
            // (A webview with a download has left that window by then:
            // `outlive_host` in `download`.)
            let p = proxy.clone();
            wv.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    let _ = p.send_event(UserEvent::Page(tab, PageEvent::CloseRequested));
                    Ok(())
                })),
                &mut token,
            )?;

            let p = proxy.clone();
            wv.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |wv, args| {
                    // A page that really loaded goes into history (checked
                    // there: web addresses only); its title so far comes along.
                    let mut ok = BOOL(0);
                    let ok = args.as_ref().is_some_and(|a| a.IsSuccess(&mut ok).is_ok()) && ok.as_bool();
                    // A navigation that ended without a page of its own
                    // (failed, cancelled, a download): the address bar goes
                    // back from the address asked for to the page shown.
                    if !ok && let Some(url) = wv.as_ref().and_then(source) {
                        let _ = p.send_event(UserEvent::Page(tab, PageEvent::Url(url)));
                    }
                    if ok
                        && let Some(args) = args
                        && let Some(wv) = wv
                        && let Some(url) = source(&wv)
                    {
                        let mut title = PWSTR::null();
                        let title =
                            if wv.DocumentTitle(&mut title).is_ok() { take_pwstr(title) } else { String::new() };
                        let mut nav = 0u64;
                        let _ = args.NavigationId(&mut nav);
                        let _ = p.send_event(UserEvent::Page(tab, PageEvent::Visited { url, title, nav }));
                    }
                    let _ = p.send_event(UserEvent::Page(tab, PageEvent::Loading(false)));
                    Ok(())
                })),
                &mut token,
            )?;

            // wry (no new-window handler given) already marks every request
            // handled, so WebView2 itself makes no window. Here we only decide
            // whether to open the URL as a tab: user-initiated, http(s) only, at
            // most MAX_URL_LEN bytes (longer is refused, not cut); in the
            // background for Ctrl+click and middle click. WebView2 does not say
            // which it was, so the modifier state (shared with the page's input
            // queue) and the last press are asked instead.
            //
            // An empty window (`window.open('')`) arrives as about:blank, and
            // is let through only as the page's own window: a sign-in button
            // opens one and sends it to an address afterwards, which the tab's
            // `NavigationStarting` above checks like any other. An address
            // Chromium refuses the page can arrive as about:blank too; that
            // opens an empty tab, never the address.
            //
            // The tab's webview is made by the app, after this handler: the
            // request is held (`hold`: a deferral) and its ticket goes with the
            // event, so the app can give the page that webview as its new
            // window (`window.opener`, `postMessage` and `close()` work, and
            // `window.open` returns a window, not null). A request that cannot
            // be held opens a tab with no link to the page, as before.
            let p = proxy.clone();
            wv.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut user = BOOL(0);
                    args.IsUserInitiated(&mut user)?;
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    let url = take_pwstr(uri);
                    #[cfg(feature = "selftest")]
                    crate::selftest::trace(&format!("new window asked for: {url:?}, by the user: {}", user.as_bool()));
                    if user.as_bool() && (is_tab_url(&url) || url == BLANK) {
                        // The page waits for the app's answer (`hold`).
                        let window = hold(&args);
                        // The thread's key state, or the key physically down now
                        // (the press may not have reached this thread's queue yet).
                        let down = |vk: u16| GetKeyState(vk as i32) < 0 || GetAsyncKeyState(vk as i32) < 0;
                        let (ctrl, shift, last) = (down(VK_CONTROL.0), down(VK_SHIFT.0), presses.last.get());
                        // The self-test fixes Ctrl here, not in the key state.
                        #[cfg(feature = "selftest")]
                        let (ctrl, fixed) = match ctrl_override() {
                            Some(down) => (down, true),
                            None => (ctrl, false),
                        };
                        let background = opens_in_background(ctrl, shift, last, Instant::now());
                        // What the choice was made from, for a self-test that fails.
                        #[cfg(feature = "selftest")]
                        crate::selftest::trace(&format!(
                            "new window: ctrl {ctrl} (fixed by the test: {fixed}) shift {shift} last press {:?} \
                             -> background {background}",
                            last.map(|(middle, at)| (if middle { "middle" } else { "other" }, at.elapsed()))
                        ));
                        // (An event that cannot be sent comes back inside the error
                        // and is dropped there, ticket included.)
                        let _ = p.send_event(UserEvent::OpenTab { opener: tab, url, background, window });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    // The press subclass on a plain window. The rest (the hooks, the host
    // bridge, which tab a click opens) is the in-app self-test's.
    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CREATE,
        };
        use windows::core::w;

        /// A message-only window of this thread.
        fn message_window() -> HWND {
            // SAFETY: a system class, static NUL-terminated name, no
            // creation data.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    None,
                    WINDOW_STYLE(0),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .expect("a message-only window")
        }

        fn notify(hwnd: HWND, msg: u32) {
            // SAFETY: plain numbers to a window of this thread.
            unsafe { SendMessageW(hwnd, WM_PARENTNOTIFY, Some(WPARAM(msg as usize)), Some(LPARAM(0))) };
        }

        #[test]
        fn records_presses_and_lets_go_when_the_window_goes() {
            let hwnd = message_window();
            let told = Rc::new(Cell::new(0));
            let count = told.clone();
            let watch = watch_window(hwnd, Box::new(move || count.set(count.get() + 1)));
            let last = || watch.last.get().map(|(middle, _)| middle);
            assert_eq!(Rc::strong_count(&watch), 2, "the subclass holds one");
            notify(hwnd, WM_CREATE);
            assert_eq!((last(), told.get()), (None, 0), "a child created is no press");
            notify(hwnd, WM_POINTERDOWN);
            assert_eq!((last(), told.get()), (None, 1), "a touch is a press, with no button");
            notify(hwnd, WM_MBUTTONDOWN);
            assert_eq!((last(), told.get()), (Some(true), 2));
            notify(hwnd, WM_LBUTTONDOWN);
            assert_eq!((last(), told.get()), (Some(false), 3));
            notify(hwnd, WM_MBUTTONDOWN);
            notify(hwnd, WM_RBUTTONDOWN);
            assert_eq!((last(), told.get()), (Some(false), 5));
            // SAFETY: this thread's window, destroyed once.
            unsafe { DestroyWindow(hwnd) }.expect("destroyed");
            assert_eq!(Rc::strong_count(&watch), 1, "WM_NCDESTROY gave its reference back");
        }

        // SetWindowSubclass may refuse another thread's window by itself;
        // this holds the outcome either way.
        #[test]
        fn never_watches_a_window_of_another_thread() {
            let (made, hwnd) = std::sync::mpsc::channel();
            let (finish, finished) = std::sync::mpsc::channel::<()>();
            let other = std::thread::spawn(move || {
                let hwnd = message_window();
                made.send(hwnd.0 as isize).unwrap();
                let _ = finished.recv();
                // SAFETY: this thread's window, destroyed once.
                unsafe { DestroyWindow(hwnd) }.expect("destroyed");
            });
            let hwnd = HWND(hwnd.recv().unwrap() as _);
            let watch = watch_window(hwnd, Box::new(|| {}));
            assert_eq!(Rc::strong_count(&watch), 1, "no subclass holds it");
            finish.send(()).unwrap();
            other.join().unwrap();
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn attach_content_events(_: &WebView, _: TabId, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
    pub fn harden_content(_: &WebView) -> Result<(), ()> {
        Ok(())
    }
    // No ticket is ever made here (`attach_content_events` does nothing).
    pub(super) fn hand_over(_: u64, _: &WebView) -> bool {
        false
    }
    pub(super) fn release(_: u64) {}
    #[cfg(feature = "selftest")]
    pub fn host_bridge(_: &WebView) -> Option<(bool, bool)> {
        None
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_only_for_ctrl_or_a_recent_middle_press() {
        let now = Instant::now();
        let ago = |ms: u64| now.checked_sub(Duration::from_millis(ms)).unwrap_or(now);
        let left = |ms: u64| Some((false, ago(ms)));
        let middle = |ms: u64| Some((true, ago(ms)));
        assert!(!opens_in_background(false, false, None, now), "plain target=_blank click");
        assert!(!opens_in_background(false, false, left(10), now));
        assert!(opens_in_background(true, false, left(10), now), "Ctrl+click");
        assert!(!opens_in_background(true, true, left(10), now), "Ctrl+Shift+click opens in front");
        assert!(opens_in_background(false, false, middle(300), now), "middle click (opens on button up)");
        assert!(!opens_in_background(false, true, middle(300), now), "Shift+middle click opens in front");
        assert!(!opens_in_background(false, false, middle(2500), now), "a stale middle press does not count");
    }
}
