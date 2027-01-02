//! WebView2 features wry does not expose. On other platforms these are no-ops
//! (and shortcuts only work while the UI webview has focus).
//!
//! # Unsafe code
//!
//! Every `unsafe` block here has a `// SAFETY:` comment, and every
//! `unsafe fn` a `# Safety` section: the lints below fail clippy otherwise
//! (for a private `unsafe fn` the section is kept by hand).
//! Most blocks are WebView2 COM calls, which rest on the same few facts.
//! Their comments name them by these words:
//!
//! - **UI thread.** A `wry::WebView` is neither `Send` nor `Sync` (it holds
//!   WebView2 interfaces, which are not), so code given `&WebView` runs on
//!   the thread that made it, the one WebView2 must be called on. WebView2
//!   calls every handler back on that thread too, so handlers may hold `Rc`
//!   and `Cell`.
//! - **Owned interfaces.** `controller()`, `webview()` and `environment()`
//!   return a reference of their own (AddRef'd), as does every `cast` and
//!   getter; each is valid while the Rust value lives, after its webview
//!   closed as well (calls then fail with an error).
//! - **Out parameters.** Each points at a local of exactly the type the
//!   method writes, alive for the call. A `PWSTR` WebView2 fills is the
//!   caller's, from `CoTaskMemAlloc`; `take_pwstr` copies it and frees it
//!   with `CoTaskMemFree`, once (a null one, left by a failed call, reads as
//!   empty and is not freed). In-parameters (`&HSTRING`, `w!` literals) are
//!   NUL-terminated and outlive the call.
//! - **Handlers.** `*Handler::create` makes a reference-counted COM object
//!   that owns its closure; WebView2 keeps a reference while it may call it,
//!   so the closure and what it captured live through every call. The
//!   arguments a handler gets are WebView2's, valid for that call. That
//!   WebView2 also lets go of a handler on the UI thread (so captured `Rc`s
//!   are dropped there) is taken from its being apartment-threaded; its
//!   documentation names no other thread.
#![deny(clippy::undocumented_unsafe_blocks, clippy::missing_safety_doc, clippy::unnecessary_safety_comment)]

use crate::app::UserEvent;
use crate::win::Origin;
use tao::event_loop::EventLoopProxy;
use wry::WebView;

pub type Proxy = EventLoopProxy<UserEvent>;

/// Why the WebView2 profile folder cannot be opened right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileBusy {
    /// A previous browser process still holds it while shutting down.
    ShuttingDown,
    /// A browser process started with other options runs on it: another
    /// build's, or the previous Taser's, still closing after the WebRTC
    /// setting was changed.
    OtherOptions,
}

impl ProfileBusy {
    /// How often a start tries again, 100 ms apart. Longer for other options:
    /// a restart is what a changed WebRTC setting asks for.
    pub fn tries(self) -> u32 {
        match self {
            ProfileBusy::ShuttingDown => 25,
            ProfileBusy::OtherOptions => 100,
        }
    }
}

/// Which kinds of data `clear_browsing_data_of` clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClearKinds {
    /// Cookies and every kind of DOM storage.
    pub site_data: bool,
    /// The disk cache.
    pub cache: bool,
    /// WebView2's own browsing history (Taser keeps its own, `history`).
    pub history: bool,
    /// The passwords WebView2 saved: only ever cleared when asked for by name.
    pub passwords: bool,
}

impl ClearKinds {
    const NONE: Self = Self { site_data: false, cache: false, history: false, passwords: false };
    /// "Clear browsing data": everything but the saved passwords.
    pub const ALL: Self = Self { site_data: true, cache: true, history: true, passwords: false };
    /// "Delete all saved passwords", and nothing else.
    pub const PASSWORDS: Self = Self { passwords: true, ..Self::NONE };
}

mod audio;
mod capture;
mod content;
mod devtools;
mod dialog;
mod download;
#[cfg(windows)]
mod edit_menu;
mod error_page;
mod extensions;
mod favicon;
mod fullscreen;
mod hang;
#[cfg(windows)]
mod identity;
#[cfg(windows)]
mod page_menu;
mod picture;
#[cfg(all(windows, feature = "selftest"))]
pub mod pixels;
mod policy;
mod popup;
mod privacy;
mod reader;
mod site;
mod suspend;
mod tools;
mod zoom;
pub use audio::*;
pub use capture::*;
pub use content::*;
pub use devtools::*;
pub use dialog::*;
pub use download::*;
#[cfg(windows)]
pub use edit_menu::*;
pub use error_page::*;
pub use extensions::*;
pub use favicon::*;
pub use fullscreen::*;
pub use hang::*;
#[cfg(windows)]
pub use identity::*;
#[cfg(windows)]
pub use page_menu::*;
pub use picture::*;
pub use policy::*;
pub use popup::*;
pub use privacy::*;
pub use reader::*;
pub use site::*;
pub use suspend::*;
pub use tools::*;
pub use zoom::*;

/// A completion not called yet; taken by whichever comes first.
#[cfg(windows)]
type Pending<T> = std::rc::Rc<std::cell::Cell<Option<Box<dyn FnOnce(T)>>>>;

/// Calls `done` once: from the handler with the outcome WebView2 reports, or
/// through the cell if the call could not even start.
#[cfg(windows)]
fn once<T: 'static>(done: impl FnOnce(T) + 'static) -> (Pending<T>, impl Fn(T)) {
    let cell: Pending<T> = std::rc::Rc::new(std::cell::Cell::new(Some(Box::new(done))));
    let later = cell.clone();
    (cell, move |v| {
        if let Some(done) = later.take() {
            done(v);
        }
    })
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::Failure;
    use crate::commands::{Mods, Shortcut};
    use crate::exit_log::{Cause, ExitLog, Process, Webview};
    use crate::keymap::{self, Chord};
    use crate::win::WinId;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::*;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
    use wry::WebViewExtWindows;

    /// Browser shortcuts, read from the native key event before the page sees
    /// it. Pages cannot synthesize these and the channel carries no data.
    pub fn attach_accelerators(view: &WebView, origin: Origin, proxy: &Proxy) -> windows::core::Result<()> {
        let controller = view.controller();
        let mut token = 0i64;
        let p = proxy.clone();
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs); GetKeyState only reads this thread's key state.
        unsafe {
            controller.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    args.KeyEventKind(&mut kind)?;
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        return Ok(());
                    }
                    let mut key = 0u32;
                    args.VirtualKey(&mut key)?;
                    let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                    args.PhysicalKeyStatus(&mut status)?;
                    let down = |vk: u16| GetKeyState(vk as i32) < 0;
                    let mods = Mods {
                        ctrl: down(VK_CONTROL.0),
                        shift: down(VK_SHIFT.0),
                        alt: status.IsMenuKeyDown.as_bool() || down(VK_MENU.0),
                    };
                    // A new shortcut is being chosen in this view: the keys
                    // are read, and do nothing else.
                    if keymap::capturing(origin) {
                        if !keymap::is_modifier(key) {
                            args.SetHandled(true)?;
                            if !status.WasKeyDown.as_bool() {
                                keymap::read_press(key);
                                let chord = Chord { vk: key, mods };
                                let _ = p.send_event(UserEvent::KeyCaptured(origin, chord));
                            }
                        }
                        return Ok(());
                    }
                    // Keys just chosen and still held down do not run yet.
                    if keymap::still_read(key, status.WasKeyDown.as_bool()) {
                        args.SetHandled(true)?;
                        return Ok(());
                    }
                    let esc_exits = crate::page_tools::esc_exits_fullscreen(origin);
                    if let Some(sc) = Shortcut::from_key_in(key, mods, esc_exits) {
                        // Swallow it either way so the page / WebView defaults
                        // (e.g. its own Ctrl+R) never run twice.
                        args.SetHandled(true)?;
                        if !status.WasKeyDown.as_bool() || sc.repeats() {
                            let _ = p.send_event(UserEvent::Shortcut(origin, sc));
                        }
                    } else if keymap::freed(key, mods) {
                        // The web view has actions of its own on some of
                        // these (F5, Alt+Left): they are switched off too, or
                        // turning a shortcut off would not. The page gets the
                        // key; a runtime too old for that does not.
                        match windows::core::Interface::cast::<ICoreWebView2AcceleratorKeyPressedEventArgs2>(&args) {
                            Ok(args) => args.SetIsBrowserAcceleratorKeyEnabled(false)?,
                            Err(_) => args.SetHandled(true)?,
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    /// Sends the app `event` whenever the keyboard goes into `view`, a tab's
    /// page or reader view or a window's strip. It is not proof that anyone
    /// pressed anything: a page's script can move the keyboard too.
    pub fn attach_focus(
        view: &WebView,
        event: impl Fn() -> UserEvent + 'static,
        proxy: &Proxy,
    ) -> windows::core::Result<()> {
        let mut token = 0i64;
        let p = proxy.clone();
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs).
        unsafe {
            view.controller().add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(move |_, _| {
                    let _ = p.send_event(event());
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    /// Reports WebView2 process failures of a tab's webview, a reader view or
    /// a window's strip (`origin`).
    pub fn attach_process_failed(view: &WebView, origin: Origin, proxy: &Proxy) -> windows::core::Result<()> {
        let webview = match origin {
            Origin::Win(_) => Webview::Strip,
            Origin::Tab(_) => Webview::Tab,
            Origin::Reader(_) => Webview::Reader,
        };
        watch_processes(view, webview, Some((origin, proxy.clone())))
    }

    /// The same for the overlay of window `win`, whose failures the app takes
    /// as the strip's.
    pub fn attach_overlay_process_failed(view: &WebView, win: WinId, proxy: &Proxy) -> windows::core::Result<()> {
        watch_processes(view, Webview::Overlay, Some((Origin::Win(win), proxy.clone())))
    }

    /// An extension popup's failures are only logged.
    pub fn attach_popup_process_failed(view: &WebView) -> windows::core::Result<()> {
        watch_processes(view, Webview::Popup, None)
    }

    /// Writes the failures `view` hears of to the log, and tells the app of
    /// those it acts on, if `tell` says whose they are.
    fn watch_processes(view: &WebView, webview: Webview, tell: Option<(Origin, Proxy)>) -> windows::core::Result<()> {
        let mut token = 0i64;
        // SAFETY: UI thread, owned interfaces, out parameters and handlers
        // (module docs).
        unsafe {
            view.webview().add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    args.ProcessFailedKind(&mut kind)?;
                    let (process, failure) = match kind {
                        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                            (Process::Browser, Some(Failure::Browser))
                        }
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                            (Process::Renderer(webview), Some(Failure::RendererExited))
                        }
                        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                            (Process::Hung(webview), Some(Failure::RendererUnresponsive))
                        }
                        // WebView2 starts it again by itself.
                        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => (Process::Gpu, None),
                        // Utility/frame processes: WebView2 recovers or only
                        // a subframe is affected.
                        _ => return Ok(()),
                    };
                    log_process_failure(process, &args);
                    if let (Some(failure), Some((origin, p))) = (failure, &tell) {
                        let _ = p.send_event(UserEvent::ProcessFailed { origin: *origin, failure });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        Ok(())
    }

    thread_local! {
        /// What has been logged of failed processes (UI thread only).
        static EXITS: std::cell::RefCell<ExitLog> = std::cell::RefCell::default();
    }

    /// Writes a failed process to the log, within `ExitLog`'s bounds. Only the
    /// reason and the exit code are read from the report: its other fields
    /// name paths and frames.
    fn log_process_failure(process: Process, args: &ICoreWebView2ProcessFailedEventArgs) {
        let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
        let mut code = 0i32;
        let known = windows::core::Interface::cast::<ICoreWebView2ProcessFailedEventArgs2>(args).is_ok_and(|a| {
            // SAFETY: UI thread, owned interfaces, out parameters (module docs).
            unsafe { a.Reason(&mut reason).is_ok() && a.ExitCode(&mut code).is_ok() }
        });
        let reason = match reason {
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNEXPECTED => "unexpected",
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE => "unresponsive",
            COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED => "terminated",
            COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED => "crashed",
            COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED => "launch failed",
            COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY => "out of memory",
            _ => "other",
        };
        let cause = known.then_some(Cause { reason, code });
        let line = EXITS.with_borrow_mut(|exits| exits.line(process, cause, std::time::Instant::now()));
        if let Some(line) = line {
            log!("{line}");
        }
    }

    pub fn stop(view: &WebView) {
        // SAFETY: UI thread, owned interfaces (module docs); Stop takes no
        // arguments.
        unsafe {
            let _ = view.webview().Stop();
        }
    }

    /// Moves the webview into `window`, without reloading its page: wry's
    /// `reparent` takes the webview's host window to the new parent, and the
    /// controller (its events, its page) stays as it is. The caller gives it
    /// bounds in the new window.
    pub fn reparent(view: &WebView, window: &tao::window::Window) -> wry::Result<()> {
        use tao::platform::windows::WindowExtWindows;
        use wry::WebViewExtWindows;
        WebViewExtWindows::reparent(view, window.hwnd())
    }

    /// Puts the webview's host window above its siblings, so it can be shown
    /// before the previous tab is hidden (hiding is the slow part).
    pub fn raise(view: &WebView) {
        restack(view, windows::Win32::UI::WindowsAndMessaging::HWND_TOP);
    }

    /// Puts the webview's host window under its siblings: the UI webview when
    /// it covers the whole window (the tab column).
    pub fn lower(view: &WebView) {
        restack(view, windows::Win32::UI::WindowsAndMessaging::HWND_BOTTOM);
    }

    fn restack(view: &WebView, place: windows::Win32::Foundation::HWND) {
        use windows::Win32::UI::WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
        // SAFETY: UI thread, owned interfaces, out parameters (module docs).
        // SetWindowPos only takes a window handle: one that is no longer a
        // window makes it fail, nothing more.
        unsafe {
            // The controller is parented to wry's per-webview host window.
            let mut host = windows::Win32::Foundation::HWND::default();
            if view.controller().ParentWindow(&mut host).is_ok() && !host.is_invalid() {
                let _ = SetWindowPos(host, Some(place), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    /// Cuts the corners of the webview's host window at its present size to
    /// `radius` (physical pixels): what is behind shows there, and gets the
    /// mouse. A failure leaves the window as it was.
    pub fn round(view: &WebView, radius: i32) {
        use windows::Win32::Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn};
        use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
        let across = radius.saturating_mul(2);
        // SAFETY: UI thread, owned interfaces, out parameters that are locals
        // (module docs). The region is ours until `SetWindowRgn` takes it;
        // when that fails it is still ours, selected nowhere, and is deleted
        // once.
        unsafe {
            let mut host = windows::Win32::Foundation::HWND::default();
            let mut size = windows::Win32::Foundation::RECT::default();
            if view.controller().ParentWindow(&mut host).is_err()
                || host.is_invalid()
                || GetClientRect(host, &mut size).is_err()
            {
                return;
            }
            // The region leaves out its right and bottom edges.
            let region =
                CreateRoundRectRgn(0, 0, size.right.saturating_add(1), size.bottom.saturating_add(1), across, across);
            if !region.is_invalid() && SetWindowRgn(host, Some(region), true) == 0 {
                let _ = DeleteObject(region.into());
            }
        }
    }

    /// Whether, and why, another WebView2 browser process holds the
    /// user-data folder: locked while it shuts down
    /// (HRESULT_FROM_WIN32(ERROR_BUSY)), or running with other environment
    /// options, those of another build or of before a changed WebRTC setting
    /// (HRESULT_FROM_WIN32(ERROR_INVALID_STATE)).
    pub fn profile_busy(e: &wry::Error) -> Option<ProfileBusy> {
        const BUSY: windows::core::HRESULT = windows::core::HRESULT(0x8007_00AA_u32 as i32);
        const INVALID_STATE: windows::core::HRESULT = windows::core::HRESULT(0x8007_139F_u32 as i32);
        let wry::Error::WebView2Error(webview2_com::Error::WindowsError(w)) = e else { return None };
        match w.code() {
            BUSY => Some(ProfileBusy::ShuttingDown),
            INVALID_STATE => Some(ProfileBusy::OtherOptions),
            _ => None,
        }
    }

    /// Destroys every child window of `window`. Used only before the first
    /// webview exists: a failed wry build leaves its empty host window behind.
    pub fn destroy_children(window: &tao::window::Window) {
        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, GW_CHILD, GetWindow};
        let parent = HWND(window.hwnd() as _);
        for _ in 0..64 {
            // SAFETY: GetWindow only reads the window tree; a stale handle
            // makes it fail.
            let Ok(child) = (unsafe { GetWindow(parent, GW_CHILD) }) else { break };
            // SAFETY: DestroyWindow takes a handle by value and fails for a
            // window that is gone or belongs to another thread; the host
            // windows wry made on this thread hold no Rust state.
            if child.is_invalid() || unsafe { DestroyWindow(child) }.is_err() {
                break;
            }
        }
    }

    /// Startup failure dialog (release builds have no console).
    pub fn fatal(message: &str) {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::HSTRING;
        // SAFETY: both HSTRINGs are NUL-terminated and live until the call
        // returns; no owner window.
        unsafe {
            MessageBoxW(None, &HSTRING::from(message), &HSTRING::from("Taser"), MB_OK | MB_ICONERROR);
        }
    }

    /// Time since this process was created, from the OS (not from `main`).
    pub fn process_uptime() -> Option<std::time::Duration> {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let ft = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
        let (mut created, mut exit, mut kernel, mut user) = Default::default();
        // SAFETY: GetCurrentProcess is the always-valid pseudo handle; the
        // four out pointers are FILETIME locals alive for the call.
        unsafe {
            GetProcessTimes(GetCurrentProcess(), &mut created, &mut exit, &mut kernel, &mut user).ok()?;
            let now = GetSystemTimeAsFileTime();
            Some(std::time::Duration::from_nanos(ft(now).checked_sub(ft(created))? * 100))
        }
    }

    /// The Windows display language of the user (`GetUserDefaultUILanguage`) as
    /// a language id: the primary language in the low 10 bits, the region above.
    pub fn ui_language() -> u16 {
        // SAFETY: the call takes no arguments and only reads the user's setting.
        unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() }
    }

    /// Whether this process runs elevated (an administrator's full token, or
    /// an administrator with UAC off); `None` if Windows would not say.
    pub fn is_elevated() -> Option<bool> {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
        use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token = HANDLE::default();
        // SAFETY: GetCurrentProcess is the always-valid pseudo handle;
        // `token` is a valid out pointer, closed below on every path after
        // it is filled.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
        let mut info = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        // SAFETY: `token` is the open token above (TOKEN_QUERY is the access
        // right GetTokenInformation needs); the buffer is a TOKEN_ELEVATION of the
        // size passed, which TokenElevation fills; `returned` is a valid
        // out pointer.
        let got = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&raw mut info).cast()),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
        };
        // SAFETY: `token` was opened above and is closed only here.
        let _ = unsafe { CloseHandle(token) };
        got.ok()?;
        Some(info.TokenIsElevated != 0)
    }

    /// Whether Ctrl is down now, whichever window has the keyboard.
    pub fn ctrl_down() -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        // SAFETY: GetAsyncKeyState takes a key code and only reads key state.
        unsafe { GetAsyncKeyState(VK_CONTROL.0.into()) < 0 }
    }

    /// `ctrl_down` for Alt.
    pub fn alt_down() -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
        // SAFETY: GetAsyncKeyState takes a key code and only reads key state.
        unsafe { GetAsyncKeyState(VK_MENU.0.into()) < 0 }
    }

    /// Whether `window` is the foreground window (not some other program's).
    pub fn is_foreground(window: &tao::window::Window) -> bool {
        use tao::platform::windows::WindowExtWindows;
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        // SAFETY: GetForegroundWindow takes nothing and returns a handle
        // that is only compared.
        unsafe { GetForegroundWindow().0 as isize == window.hwnd() }
    }

    /// Clears `what` of the profile: cookies and DOM storage
    /// (ALL_DOM_STORAGE: local storage, IndexedDB, Web SQL, cache storage,
    /// file systems), the disk cache, WebView2's own browsing history, the
    /// saved passwords.
    /// `done(true)` once that succeeded, or at once if nothing is chosen;
    /// `done(false)` if it failed or could not start. Autofill and download
    /// history are kept.
    ///
    /// Named kinds, not ALL_SITE: Microsoft may add new kinds to ALL_SITE
    /// later, and the extensions' own storage (uBOL's settings and rules)
    /// must survive a clear. With `since` (seconds since the epoch), only what
    /// WebView2 dates from then on.
    pub fn clear_browsing_data_of(
        view: &WebView,
        what: ClearKinds,
        since: Option<u64>,
        done: impl FnOnce(bool) + 'static,
    ) {
        clear_kinds(view, data_kinds(what), since, done);
    }

    /// Clears all of a profile that is about to be deleted: ALL_PROFILE, what
    /// "should be wiped to make it look like a new profile". Only for a
    /// deleted container's: it has no extensions whose storage must stay.
    pub fn clear_whole_profile(view: &WebView, done: impl FnOnce(bool) + 'static) {
        clear_kinds(view, COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE, None, done);
    }

    fn clear_kinds(
        view: &WebView,
        kinds: COREWEBVIEW2_BROWSING_DATA_KINDS,
        since: Option<u64>,
        done: impl FnOnce(bool) + 'static,
    ) {
        use std::{cell::Cell, rc::Rc};
        use windows::core::Interface;
        if kinds.0 == 0 {
            done(true);
            return;
        }
        let done = Rc::new(Cell::new(Some(done)));
        let later = done.clone();
        let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |r| {
            if let Some(done) = later.take() {
                done(r.is_ok());
            }
            Ok(())
        }));
        // SAFETY: UI thread, owned interfaces and handlers (module docs).
        let started = unsafe {
            view.webview()
                .cast::<ICoreWebView2_13>()
                .and_then(|w| w.Profile())
                .and_then(|p| p.cast::<ICoreWebView2Profile2>())
                .and_then(|p| match since {
                    None => p.ClearBrowsingData(kinds, &handler),
                    // To the end of the year 9999, not to now: what was dated
                    // before the clock was set back goes too.
                    Some(start) => p.ClearBrowsingDataInTimeRange(kinds, start as f64, 253_402_300_799.0, &handler),
                })
        };
        if let Err(e) = started {
            log!("cannot clear browsing data: {e}");
            if let Some(done) = done.take() {
                done(false);
            }
        }
    }

    /// WebView2's kinds for `what`: the named ones only, never ALL_SITE or
    /// ALL_PROFILE, as extensions keep their data in the profiles cleared
    /// this way.
    fn data_kinds(what: ClearKinds) -> COREWEBVIEW2_BROWSING_DATA_KINDS {
        let mut bits = 0;
        if what.site_data {
            bits |= COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES.0;
        }
        if what.cache {
            bits |= COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0;
        }
        if what.history {
            bits |= COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY.0;
        }
        if what.passwords {
            bits |= COREWEBVIEW2_BROWSING_DATA_KINDS_PASSWORD_AUTOSAVE.0;
        }
        COREWEBVIEW2_BROWSING_DATA_KINDS(bits)
    }

    /// Runs this thread's messages (WebView2 answers through them) until
    /// `done()` or `timeout`; true if `done()`. For the few places that must
    /// wait for WebView2 before going on (clearing data at exit and start);
    /// tao holds back its own events meanwhile, as when wry makes a webview.
    pub fn pump_until(timeout: std::time::Duration, done: &dyn Fn() -> bool) -> bool {
        pump(timeout, done, |_| true)
    }

    /// `pump_until` once tao's event loop is over (Windows is ending the
    /// session). tao panics if its hidden window is then handed the message
    /// that ends a timed wait ("cannot move state from Destroyed"), so that
    /// window's messages are taken off the queue and dropped: nothing of
    /// Taser's would run for them any more.
    pub fn pump_until_loop_over(timeout: std::time::Duration, done: &dyn Fn() -> bool) -> bool {
        pump(timeout, done, |window| !is_tao_target(window))
    }

    /// An event loop for a test. Every test that makes one takes it from here:
    /// tao registers its window class with the callback of the first loop's
    /// event type, so a second type in one process is read as the first (the
    /// test binary then crashes).
    #[cfg(test)]
    pub fn test_event_loop() -> tao::event_loop::EventLoop<&'static str> {
        use tao::platform::windows::EventLoopBuilderExtWindows;
        tao::event_loop::EventLoopBuilder::with_user_event().with_any_thread(true).build()
    }

    /// The class of the hidden window tao's event loop takes its own messages
    /// through (tao 0.37; a test says if an update renames it).
    const TAO_TARGET_CLASS: &str = "Tao Thread Event Target";

    fn is_tao_target(window: HWND) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
        let mut name = [0u16; 64];
        // SAFETY: the call writes at most the length of the local buffer it is
        // given, and fails (0) for no window or one that is gone.
        let len = unsafe { GetClassNameW(window, &mut name) };
        let name = name.get(..usize::try_from(len).unwrap_or(0));
        name.is_some_and(|name| name.iter().copied().eq(TAO_TARGET_CLASS.encode_utf16()))
    }

    fn pump(timeout: std::time::Duration, done: &dyn Fn() -> bool, hands_on: impl Fn(HWND) -> bool) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostQuitMessage, QS_ALLINPUT,
            TranslateMessage, WM_QUIT,
        };
        let end = std::time::Instant::now() + timeout;
        loop {
            if done() {
                return true;
            }
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            // SAFETY: `msg` is a MSG local, filled by PeekMessageW before it
            // is read; the calls run this thread's own queue, as its event
            // loop does, and the wait passes no handles.
            unsafe {
                let mut msg = MSG::default();
                // A queue that never empties must not outlast the wait either.
                while std::time::Instant::now() < end && PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == WM_QUIT {
                        // Not ours to take: put it back for the event loop.
                        PostQuitMessage(msg.wParam.0 as i32);
                        return done();
                    }
                    if !hands_on(msg.hwnd) {
                        continue;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                    if done() {
                        return true;
                    }
                }
                let left = end.saturating_duration_since(std::time::Instant::now());
                let wait = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).min(50);
                MsgWaitForMultipleObjects(None, false, wait, QS_ALLINPUT);
            }
        }
    }

    /// Saves a PNG of what the webview currently shows (self-test only).
    #[cfg(feature = "selftest")]
    pub fn capture_png(view: &WebView, path: &std::path::Path) -> windows::core::Result<()> {
        CAPTURES_OPEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let started = start_capture(view, path);
        if started.is_err() {
            CAPTURES_OPEN.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
        started
    }

    #[cfg(feature = "selftest")]
    fn start_capture(view: &WebView, path: &std::path::Path) -> windows::core::Result<()> {
        use windows::Win32::System::Com::{STGM_CREATE, STGM_WRITE};
        use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
        use windows::core::HSTRING;
        // SAFETY: UI thread, owned interfaces and handlers (module docs); the
        // path HSTRING outlives the call. The completion handler holds a
        // reference to the stream until WebView2 is done writing to it.
        unsafe {
            let stream = SHCreateStreamOnFileEx(
                &HSTRING::from(path.as_os_str()),
                (STGM_CREATE | STGM_WRITE).0,
                0x80, // FILE_ATTRIBUTE_NORMAL
                true,
                None,
            )?;
            let keep = stream.clone();
            view.webview().CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &CapturePreviewCompletedHandler::create(Box::new(move |_| {
                    drop(keep); // flush + close the file
                    CAPTURES_OPEN.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })),
            )
        }
    }

    // What runs without a webview. The rest (shortcuts, crashes, clearing,
    // raising, the foreground check, capture) is the in-app self-test's.
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::cell::Cell;
        use windows::Win32::UI::WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, PostQuitMessage, WM_QUIT};
        use windows::core::HRESULT;

        #[test]
        fn clears_only_the_named_kinds() {
            let none = ClearKinds::NONE;
            assert_eq!(data_kinds(none).0, 0, "nothing chosen asks for nothing");
            let all = data_kinds(ClearKinds::ALL).0;
            let named = COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE.0
                | COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES.0
                | COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0
                | COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY.0;
            assert_eq!(all, named);
            assert_ne!(
                all & COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE.0,
                COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE.0
            );
            assert_ne!(all & COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE.0, COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE.0);
            let cache = data_kinds(ClearKinds { cache: true, ..none }).0;
            assert_eq!(cache, COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0);
            let history = data_kinds(ClearKinds { history: true, ..none }).0;
            assert_eq!(history, COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY.0);
            let site = data_kinds(ClearKinds { site_data: true, ..none }).0;
            assert_eq!(site & (COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0 | history), 0, "site data only");
            let passwords = data_kinds(ClearKinds::PASSWORDS).0;
            assert_eq!(passwords, COREWEBVIEW2_BROWSING_DATA_KINDS_PASSWORD_AUTOSAVE.0, "passwords only");
            assert_eq!(all & passwords, 0, "clearing browsing data keeps the passwords");
        }

        fn wry_error(hr: u32) -> wry::Error {
            let e = windows::core::Error::from_hresult(HRESULT(hr as i32));
            wry::Error::WebView2Error(webview2_com::Error::WindowsError(e))
        }

        #[test]
        fn tells_a_busy_profile_by_its_hresult() {
            assert_eq!(profile_busy(&wry_error(0x8007_00AA)), Some(ProfileBusy::ShuttingDown));
            assert_eq!(profile_busy(&wry_error(0x8007_139F)), Some(ProfileBusy::OtherOptions));
            assert_eq!(profile_busy(&wry_error(0x8007_0005)), None, "access denied is not busy");
            assert_eq!(profile_busy(&wry_error(0x8000_4005)), None);
        }

        #[test]
        fn windows_answers_process_questions() {
            assert!(is_elevated().is_some(), "a process may always read its own token");
            let up = process_uptime().expect("creation time of this process");
            assert!(up < std::time::Duration::from_secs(24 * 3600), "{up:?}");
        }

        #[test]
        fn pumping_stops_when_done_or_out_of_time() {
            let calls = Cell::new(0);
            let third = || {
                calls.set(calls.get() + 1);
                calls.get() >= 3
            };
            assert!(pump_until(std::time::Duration::from_secs(5), &third));
            assert_eq!(calls.get(), 3);
            let start = std::time::Instant::now();
            assert!(!pump_until(std::time::Duration::from_millis(30), &|| false));
            assert!(start.elapsed() >= std::time::Duration::from_millis(30));
        }

        /// What `pump` does not hand on is taken off the queue and dropped.
        #[test]
        fn pumping_hands_on_only_what_it_is_told_to() {
            use windows::Win32::Foundation::{LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, HWND_MESSAGE, IsWindow, PostMessageW, WINDOW_EX_STYLE, WINDOW_STYLE,
                WM_CLOSE,
            };
            use windows::core::w;

            let window = || {
                // SAFETY: a message-only window of a system class, made on this
                // thread; the class name is a static string.
                unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE::default(),
                        w!("STATIC"),
                        None,
                        WINDOW_STYLE::default(),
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
                .expect("a test window")
            };
            let (allowed, held) = (window(), window());
            for target in [held, allowed] {
                // SAFETY: posts to a window this thread made; no data goes with it.
                unsafe { PostMessageW(Some(target), WM_CLOSE, WPARAM(0), LPARAM(0)) }.expect("posted");
            }
            // A window that gets WM_CLOSE is destroyed: it shows what it got.
            // SAFETY: IsWindow only looks the handle up.
            let open = |window| unsafe { IsWindow(Some(window)) }.as_bool();
            assert!(pump(std::time::Duration::from_secs(5), &|| !open(allowed), |w| w != held));
            assert!(open(held), "the message held back did not reach its window");
            // SAFETY: a window this thread made.
            unsafe { DestroyWindow(held) }.expect("destroyed");
        }

        #[test]
        fn pumping_ends_on_time_with_a_queue_that_never_empties() {
            use windows::Win32::Foundation::{LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

            let start = std::time::Instant::now();
            // Every message handed on brings the next one (for 5 s at most, so
            // that a pump without a deadline fails here and does not hang).
            let again = || {
                if start.elapsed() < std::time::Duration::from_secs(5) {
                    // SAFETY: a message to this thread's own queue, without data.
                    let _ = unsafe { PostMessageW(None, WM_APP, WPARAM(0), LPARAM(0)) };
                }
                false
            };
            assert!(!pump_until(std::time::Duration::from_millis(50), &again));
            assert!(start.elapsed() < std::time::Duration::from_secs(2), "{:?}", start.elapsed());
        }

        /// `pump_until_loop_over` knows tao's hidden window by its class name,
        /// which is tao's own affair and may change with an update.
        #[test]
        fn tao_still_names_its_hidden_window_as_expected() {
            use windows::Win32::Foundation::LPARAM;
            use windows::Win32::System::Threading::GetCurrentThreadId;
            use windows::Win32::UI::WindowsAndMessaging::EnumThreadWindows;
            use windows::core::BOOL;

            unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
                if is_tao_target(window) {
                    // SAFETY: `found` is the address of the test's `found`,
                    // alive for the whole enumeration, on this thread.
                    unsafe { *(found.0 as *mut bool) = true };
                }
                true.into()
            }
            let _event_loop = test_event_loop();
            let mut found = false;
            // SAFETY: `look` only writes through the address of `found`, and
            // the call returns after its last use of it.
            unsafe {
                let _ = EnumThreadWindows(GetCurrentThreadId(), Some(look), LPARAM(&raw mut found as isize));
            }
            assert!(found, "no window of class {TAO_TARGET_CLASS:?}");
            assert!(!is_tao_target(HWND::default()), "a thread message has no window");
        }

        #[test]
        fn pumping_leaves_wm_quit_for_the_event_loop() {
            // SAFETY: posts to this test thread's own queue.
            unsafe { PostQuitMessage(7) };
            let start = std::time::Instant::now();
            assert!(!pump_until(std::time::Duration::from_secs(5), &|| false));
            assert!(start.elapsed() < std::time::Duration::from_secs(5), "WM_QUIT ends the wait");
            let mut msg = MSG::default();
            // SAFETY: `msg` is a MSG local; this thread's own queue.
            let quit = unsafe { PeekMessageW(&mut msg, None, WM_QUIT, WM_QUIT, PM_REMOVE) };
            assert!(quit.as_bool(), "WM_QUIT is back in the queue");
            assert_eq!(msg.wParam.0, 7, "with its exit code");
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    use crate::app::UserEvent;
    use crate::tabs::TabId;
    use crate::win::WinId;

    pub fn attach_accelerators(_: &WebView, _: Origin, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
    pub fn attach_focus(_: &WebView, _: impl Fn() -> UserEvent + 'static, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
    pub fn attach_process_failed(_: &WebView, _: Origin, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
    pub fn attach_overlay_process_failed(_: &WebView, _: WinId, _: &Proxy) -> Result<(), ()> {
        Ok(())
    }
    pub fn attach_popup_process_failed(_: &WebView) -> Result<(), ()> {
        Ok(())
    }
    pub fn stop(view: &WebView) {
        let _ = view.evaluate_script("window.stop()");
    }
    pub fn raise(_: &WebView) {}
    pub fn lower(_: &WebView) {}
    pub fn round(_: &WebView, _: i32) {}
    pub fn reparent(_: &WebView, _: &tao::window::Window) -> wry::Result<()> {
        Ok(())
    }
    pub fn profile_busy(_: &wry::Error) -> Option<ProfileBusy> {
        None
    }
    pub fn destroy_children(_: &tao::window::Window) {}
    pub fn fatal(_: &str) {}
    pub fn process_uptime() -> Option<std::time::Duration> {
        None
    }
    pub fn ui_language() -> u16 {
        0
    }
    pub fn is_elevated() -> Option<bool> {
        None
    }
    pub fn ctrl_down() -> bool {
        false
    }
    pub fn alt_down() -> bool {
        false
    }
    pub fn is_foreground(_: &tao::window::Window) -> bool {
        true
    }
    pub fn clear_whole_profile(_: &WebView, done: impl FnOnce(bool) + 'static) {
        done(false);
    }
    pub fn clear_browsing_data_of(_: &WebView, _: ClearKinds, _: Option<u64>, done: impl FnOnce(bool) + 'static) {
        done(false);
    }
    pub fn pump_until(_: std::time::Duration, done: &dyn Fn() -> bool) -> bool {
        done()
    }
    pub fn pump_until_loop_over(_: std::time::Duration, done: &dyn Fn() -> bool) -> bool {
        done()
    }
    #[cfg(feature = "selftest")]
    pub fn capture_png(_: &WebView, _: &std::path::Path) -> Result<(), ()> {
        Err(())
    }
}

pub use imp::*;

/// Screenshots started and not finished: WebView2 takes them later, so what
/// is on screen must not change before (self-test only).
#[cfg(feature = "selftest")]
static CAPTURES_OPEN: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

#[cfg(feature = "selftest")]
pub fn captures_open() -> i64 {
    CAPTURES_OPEN.load(std::sync::atomic::Ordering::SeqCst)
}

// Keeps "every unsafe block has a SAFETY comment, and every file has tests"
// true. The comments themselves are clippy's to check (the `deny` above
// works on the syntax tree, so formatting cannot fool it); this checks the
// `deny` is still there, and that each file has unit tests or names the
// self-test checks or manual checklist section that cover it, and that
// those still exist.
#[cfg(test)]
mod coverage {
    use std::path::Path;

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The module docs (`//!` lines) as one line of text.
    fn module_docs(source: &str) -> String {
        source.lines().filter_map(|l| l.trim_start().strip_prefix("//!")).map(str::trim).collect::<Vec<_>>().join(" ")
    }

    /// The paragraph of `docs` that starts with `label`, up to the next
    /// paragraph (an empty doc line joins as two spaces).
    fn paragraph<'a>(docs: &'a str, label: &str) -> Option<&'a str> {
        let rest = &docs[docs.find(label)? + label.len()..];
        Some(rest.split("  ").next().unwrap_or(rest))
    }

    /// The `code` spans of `text`.
    fn spans(text: &str) -> Vec<&str> {
        text.split('`').skip(1).step_by(2).collect()
    }

    #[test]
    fn unsafe_code_here_must_say_why_it_is_sound() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let source: String = read(&root.join("src/native/mod.rs")).split_whitespace().collect();
        let deny = source.find("#![deny(").map(|at| &source[at..]).expect("an inner deny attribute");
        let deny = &deny[..deny.find(")]").expect("the attribute ends")];
        for lint in ["undocumented_unsafe_blocks", "missing_safety_doc", "unnecessary_safety_comment"] {
            assert!(deny.contains(&format!("clippy::{lint}")), "src/native/mod.rs no longer denies clippy::{lint}");
        }
    }

    #[test]
    fn every_file_is_tested_or_says_what_tests_it() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let selftest = read(&root.join("src/selftest.rs"));
        let mut files = 0;
        for entry in std::fs::read_dir(root.join("src/native")).expect("src/native") {
            let path = entry.expect("a directory entry").path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            files += 1;
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let source = read(&path);
            let docs = module_docs(&source);
            let checks = paragraph(&docs, "Self-test checks:").map(spans).unwrap_or_default();
            for check in &checks {
                assert!(selftest.contains(&format!("\"{check}\"")), "{name}: no self-test check `{check}`");
            }
            let manual = paragraph(&docs, "Manual checklist:").map(|text| {
                let doc = spans(text).into_iter().find(|s| s.starts_with("docs/")).expect("names a docs/ file");
                let heading = text.split('"').nth(1).expect("names a section in quotes");
                let page = read(&root.join(doc));
                assert!(
                    page.lines().any(|l| l == format!("## {heading}")),
                    "{name}: no section \"{heading}\" in {doc}"
                );
            });
            assert!(
                source.contains("#[cfg(test)]") || !checks.is_empty() || manual.is_some(),
                "{name} has no unit tests, and its module docs name no self-test checks or manual checklist"
            );
        }
        assert!(files >= 15, "found only {files} files in src/native");
    }
}
