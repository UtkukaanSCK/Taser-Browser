// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// On other systems the stand-ins in `src/native` do nothing yet
// (docs/macos-design.md), so much of the shared code is never reached there.
// Windows, where all of it runs, keeps both lints.
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

// First: its `log!` macro is used by every module below.
#[macro_use]
mod log;
mod app;
mod autostart;
mod bookmarks;
mod bookmarks_html;
// Setup uses the rest of it (`installer/`).
#[allow(dead_code)]
mod browsers;
mod close_ask;
mod commands;
mod containers;
mod crx;
mod cws;
mod default_browser;
mod downloads;
mod error_page;
mod exit_clear;
mod exit_log;
mod ext_ui;
mod extensions;
mod firstrun;
mod full_page;
mod history;
mod i18n;
mod import;
mod instance;
mod keymap;
mod menu;
mod native;
mod nav_list;
mod net;
mod newtab;
mod newtab_look;
mod newtab_picture;
mod overlay;
mod page_tools;
mod pip;
mod policy;
mod popup;
mod privacy;
mod private;
mod reader;
mod screenshot;
mod search;
#[cfg(feature = "selftest")]
mod selftest;
mod session;
mod settings;
mod shortcut_page;
mod site_info;
mod site_list;
mod siteicons;
mod sleep;
mod store;
mod strip;
mod tab_groups;
mod tabs;
#[cfg(feature = "selftest")]
mod testhosts;
mod theme;
mod timing;
mod toolbar;
mod top_rows;
mod ui;
mod update;
mod url;
mod url_clean;
mod webstore;
mod win;

use app::{App, NewWindow, UserEvent};
use exit_log::End;
use std::path::Path;
use tabs::Placement;
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};

fn main() {
    let dir = store::data_dir();
    log::init(dir.as_deref());
    log::install_panic_hook();
    // A panic removes the test hosts' keys too.
    #[cfg(feature = "selftest")]
    testhosts::install_panic_hook();
    // For the manual checklist: a forced panic before any window, whose line
    // (with the address hidden) must land in the self-test profile's log.
    #[cfg(feature = "selftest")]
    if std::env::var_os("XB_SELFTEST_PANIC").is_some_and(|v| v == "1") {
        panic!("forced by XB_SELFTEST_PANIC=1 (https://example.com/must-not-appear)");
    }
    // The first argument: an address to open (as typed in the address bar).
    let arg = std::env::args_os().nth(1).and_then(|a| a.into_string().ok());
    // Which suites a self-test runs: a misspelt name stops it here, before it
    // can hand over to a running instance or pass with fewer steps.
    #[cfg(feature = "selftest")]
    if let Err(why) = selftest::choose_suites() {
        log!("{why}");
        selftest::suites_failed(&why);
        std::process::exit(2);
    }
    // A second start hands its address to the running instance and exits.
    let _instance = match dir.as_deref().map(|d| instance::start(d, arg.as_deref())) {
        Some(instance::Start::HandedOver) => return exit_log::ended(End::HandedOver),
        // `start` has logged it, before its dialog.
        Some(instance::Start::Unreachable) => std::process::exit(1),
        Some(instance::Start::First(guard)) => Some(guard),
        None => None,
    };
    // The self-test's second process must only ever hand over: if it became
    // the first instance, stop before any window, profile or test code.
    #[cfg(feature = "selftest")]
    if std::env::var_os("XB_SELFTEST_CHILD").is_some() {
        log!("self-test child found no instance to hand over to");
        std::process::exit(3);
    }
    if let Err(e) = run(dir.as_deref(), arg.as_deref()) {
        log!("{e}");
        let (key, message) = startup_error(&e);
        // Before the dialog, which waits for the user.
        exit_log::ended(End::Failed(key));
        #[cfg(feature = "selftest")]
        testhosts::finish();
        if !timing::quit_when_ready() {
            native::fatal(&message);
        }
        std::process::exit(1);
    }
}

/// The startup failure dialog's text, and the key it goes by in the log.
fn startup_error(e: &wry::Error) -> (&'static str, String) {
    match native::profile_busy(e) {
        Some(native::ProfileBusy::ShuttingDown) => {
            ("startup.shutting-down", i18n::t("startup.shutting-down").to_string())
        }
        Some(native::ProfileBusy::OtherOptions) => {
            ("startup.other-options", i18n::t("startup.other-options").to_string())
        }
        None => ("startup.no-runtime", i18n::tf("startup.no-runtime", &[("error", &e.to_string())])),
    }
}

/// The monitors now attached, the primary first.
fn monitors(target: &EventLoopWindowTarget<UserEvent>) -> Vec<session::Rect> {
    let rect = |m: &tao::monitor::MonitorHandle| {
        let (p, s) = (m.position(), m.size());
        session::Rect { x: p.x, y: p.y, w: s.width as i32, h: s.height as i32 }
    };
    let primary = target.primary_monitor().map(|m| rect(&m));
    let mut all: Vec<_> = target.available_monitors().map(|m| rect(&m)).collect();
    all.sort_by_key(|r| Some(*r) != primary);
    all
}

/// The exe's icon (resource 1, see build.rs) at `size` logical pixels.
#[cfg(windows)]
fn icon(size: f64, scale: f64) -> Option<tao::window::Icon> {
    use tao::platform::windows::IconExtWindows;
    let px = (size * scale).round() as u32;
    tao::window::Icon::from_resource(1, Some(PhysicalSize::new(px, px))).ok()
}

/// A browser window, shown with the theme's background so the first frame
/// is not white. It opens at `state`, moved onto a monitor that is still
/// there, or where Windows puts it when `state` is unset. Returns the
/// window and the place it was given (`state` as it is when none was saved).
/// A private window says so in its caption from the start.
fn make_window(
    target: &EventLoopWindowTarget<UserEvent>,
    theme: Option<tao::window::Theme>,
    state: session::WindowState,
    private: bool,
) -> wry::Result<(Window, session::WindowState)> {
    let mut placement = state;
    let mut builder = WindowBuilder::new()
        .with_title(if private { i18n::t("window.title-private") } else { "Taser" })
        .with_min_inner_size(LogicalSize::new(570.0, 240.0))
        .with_decorations(false)
        .with_theme(theme);
    builder = if state.is_set() {
        let r = session::place(state.rect(), &monitors(target));
        placement = session::WindowState { x: r.x, y: r.y, width: r.w as u32, height: r.h as u32, ..state };
        builder
            .with_position(PhysicalPosition::new(r.x, r.y))
            .with_inner_size(PhysicalSize::new(r.w as u32, r.h as u32))
            .with_maximized(state.maximized)
    } else {
        builder.with_inner_size(LogicalSize::new(1200.0, 800.0))
    };
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        // Keeps the native shadow and the invisible left/right/bottom resize
        // borders; the top edge is handled by the UI strip.
        builder = builder.with_undecorated_shadow(true);
        let scale = target.primary_monitor().map_or(1.0, |m| m.scale_factor());
        // Caption/Alt+Tab (small) and taskbar (big) icons.
        builder = builder.with_window_icon(icon(16.0, scale)).with_taskbar_icon(icon(32.0, scale));
    }
    // Created hidden so the first frame already has the theme's background.
    let window = builder.with_visible(false).build(target).map_err(|e| wry::Error::Io(std::io::Error::other(e)))?;
    window.set_background_color(Some(app::background(window.theme())));
    window.set_visible(true);
    Ok((window, placement))
}

/// Makes a window `app` asked for (`App::request_window`) and its first
/// tab(s): the saved ones of a window of the last session, else one new tab.
/// Done from the event loop, the only place a window can be made. A window
/// that cannot be made is logged and left out.
fn open_window(app: &mut App, target: &EventLoopWindowTarget<UserEvent>, new: NewWindow) {
    // A private window has no saved tabs and takes no tab from another window:
    // nothing of it is kept, and a page does not change profile.
    if new.private && (new.saved.is_some() || new.closed.is_some() || new.tab.is_some()) {
        return log!("a private window was asked for with tabs: refused");
    }
    let saved = new.saved.as_ref().or_else(|| new.closed.as_ref().and_then(strip::Taken::window));
    // Beside the window a moved tab comes from, else the one focused last.
    let home = new.tab.and_then(|tab| app.window_of_tab(tab)).unwrap_or_else(|| app.wins.focused());
    let beside = app.wins.get(home).map(|w| w.placement).unwrap_or_default();
    let state = match saved {
        Some(saved) if saved.window.is_set() => saved.window,
        _ => session::cascade(beside, &monitors(target)),
    };
    let theme = app.settings.value.appearance.window_theme();
    let made = make_window(target, theme, state, new.private)
        .map_err(|e| format!("cannot make a window: {e}"))
        .and_then(|(window, placement)| {
            app.add_window(window, placement, new.private).map_err(|e| format!("cannot make a window's strip: {e}"))
        });
    let id = match made {
        Ok(id) => id,
        Err(e) => {
            // A closed window keeps its place in the list, for the next try.
            if let Some(taken) = new.closed {
                app.closed.put_back(taken);
            }
            // The start that asked for it still has something to see.
            if new.to_front {
                instance::bring_forward(&app.win().window);
            }
            return log!("{e}");
        }
    };
    if let Some(tab) = new.tab {
        // The window has the moved tab alone; one that cannot move (it is gone,
        // or the only one of its window now) leaves no window behind.
        if app.move_tab(tab, id) {
            session::track_window(app);
        } else {
            log!("tab {tab} did not move to a new window");
            app.close_window(id);
        }
        return;
    }
    let restored = saved.and_then(|saved| session::restore_window(app, saved));
    if restored.is_none() {
        // A private window opens on its new tab page, which says what is kept.
        let start = match (&new.url, new.private) {
            (Some(address), _) => address.clone(),
            (None, true) => url::BLANK.to_string(),
            (None, false) => app.settings.start_url().to_string(),
        };
        if let Err(e) = app.open_tab(&start, Placement::End, true) {
            // A window with no tab has nothing to show.
            log!("cannot make a window's first tab: {e}");
            app.close_window(id);
            if new.to_front {
                instance::bring_forward(&app.win().window);
            }
            return;
        }
    }
    session::track_window(app);
    app.persist.changed();
    if new.to_front
        && let Some(win) = app.wins.get(id)
    {
        instance::bring_forward(&win.window);
        #[cfg(feature = "selftest")]
        {
            app.brought_forward = Some(id);
        }
    }
}

/// Makes every window `app` has asked for.
fn open_asked_windows(app: &mut App, target: &EventLoopWindowTarget<UserEvent>) {
    while let Some(new) = app.take_new_window() {
        open_window(app, target, new);
    }
}

fn run(dir: Option<&Path>, arg: Option<&str>) -> wry::Result<()> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    if let Some(dir) = dir
        && let Err(e) = instance::listen(dir, event_loop.create_proxy())
    {
        log!("later starts cannot reach this one: {e}");
    }
    #[cfg(feature = "selftest")]
    selftest::prepare_profile(dir);
    let (persist, saved, saved_window) = session::Persist::open(dir);
    // Read before the window and the UI are made: both are made light or
    // dark as it says.
    let settings = settings::State::open(dir);

    // The window focused last in the last session, at its place (see
    // `session::track_window` for how it is kept).
    let (window, placement) = make_window(&event_loop, settings.value.appearance.window_theme(), saved_window, false)?;
    timing::mark("window-shown");

    let mut app = App::new(window, event_loop.create_proxy(), settings)?;
    app.win_mut().placement = placement;
    app.persist = persist;
    // Nothing read yet: that waits until the UI is up (see `history`).
    app.history = history::History::new(dir);
    app.bookmarks = bookmarks::Bookmarks::new(dir);
    app.icons = siteicons::SiteIcons::new(dir);
    app.containers = containers::Containers::open(dir);
    app.extensions = extensions::Extensions::open(dir);
    app.update = update::State::open(dir);
    newtab_look::load(&mut app);
    session::track_window(&mut app);
    timing::mark("ui-webview-created");

    // What could not be deleted of a deleted container. Before the clear
    // below, which then waits for these purges and does not repeat them.
    containers::purge_pending(&mut app);
    // What clearing at quit left undone (a crash, say), before any page
    // loads; with history cleared the last session's tabs go with it.
    let forget_tabs = exit_clear::at_start(&mut app);

    // The last session's tabs (only the active one loads now), then the
    // address given on the command line in a new tab; else one blank tab
    // (or the home page, as the settings ask).
    let restored = if forget_tabs { None } else { session::restore(&mut app, &saved) };
    match arg.and_then(instance::url_from_arg) {
        Some(start) => {
            app.open_tab(&start, Placement::End, true)?;
        }
        None if restored.is_none() => {
            let start = app.settings.start_url().to_string();
            app.open_tab(&start, Placement::End, true)?;
        }
        None => {}
    }
    // The other windows of the last session, as asked by the same settings.
    // The first window stays the one focused last.
    if !forget_tabs && app.settings.value.startup == settings::Startup::Last {
        for other in saved.others {
            app.request_window(NewWindow { saved: Some(other), ..NewWindow::default() });
        }
        open_asked_windows(&mut app, &event_loop);
        app.wins.focus(win::WinId::FIRST);
        app.wins.select(win::WinId::FIRST);
        app.win().window.set_focus();
    }
    // The download folder is the content profile's: set through a tab.
    settings::apply(&mut app);
    timing::mark("first-tab-created");

    #[cfg(feature = "selftest")]
    selftest::start(event_loop.create_proxy());
    // The daily extension update check and Taser's own (the self-test
    // sends its ticks, and Taser's check never asks from it).
    #[cfg(not(feature = "selftest"))]
    webstore::start_update_timer(event_loop.create_proxy());

    event_loop.run(move |event, target, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(ev) => app.handle(ev),
            // A window event is for the window it names; one that is not ours
            // (it closed meanwhile) falls to the last arm and is dropped.
            Event::WindowEvent { window_id, event, .. } if app.select_window(window_id) => match event {
                // Only this window; the last one's closing quits.
                WindowEvent::CloseRequested => close_ask::request(&mut app, close_ask::Closing::Window),
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    overlay::on_window_changed(&mut app);
                    popup::on_window_changed(&mut app);
                    app.layout();
                    app.mark_dirty(); // maximize state may have changed
                    session::track_window(&mut app);
                }
                WindowEvent::Moved(_) => {
                    overlay::on_window_changed(&mut app);
                    popup::on_window_changed(&mut app);
                    session::track_window(&mut app);
                }
                WindowEvent::Focused(true) => {
                    // This window was focused last: it is the one a second
                    // start's address goes to and the first one saved.
                    // Only a change of window is worth a save, not every Alt+Tab back.
                    let id = app.wins.current_id();
                    if app.wins.focus(id) {
                        app.persist.changed();
                    }
                    // A result held back while a private window was in front.
                    import::on_window_focused(&mut app);
                }
                WindowEvent::Focused(false) => {
                    overlay::on_window_unfocused(&mut app);
                    popup::on_window_unfocused(&mut app);
                }
                WindowEvent::ThemeChanged(theme) => app.on_theme(theme),
                _ => {}
            },
            Event::MainEventsCleared => app.flush(),
            Event::LoopDestroyed => {
                native::forget_all_downloads();
                // However the run ended, the keys do not stay.
                #[cfg(feature = "selftest")]
                testhosts::finish();
                let fatal = app.fatal.take();
                // Before the dialog, which waits for the user.
                exit_log::ended(match fatal {
                    Some(fatal) => End::Failed(fatal.key()),
                    None if app.quit => End::Quit,
                    None => End::ByWindows,
                });
                if let Some(fatal) = fatal {
                    for (_, w) in app.wins.iter() {
                        w.window.set_visible(false);
                    }
                    if !timing::quit_when_ready() {
                        native::fatal(fatal.text());
                    }
                }
            }
            _ => {}
        }
        // Windows asked for during the event (Ctrl+N, the menu) are made now.
        open_asked_windows(&mut app, target);
        if app.quit {
            // An update under way stops; its download is not run.
            update::page::on_quit(&mut app);
            // Last save, while every tab is still there.
            session::save_at_exit(&mut app);
            // Before a clear on exit, so that nothing is still copying history.
            import::on_quit(&mut app);
            exit_clear::at_exit(&mut app);
            if !app.history.flush_now(std::time::Duration::from_secs(2)) {
                log!("history not fully written at exit");
            }
            if !app.icons.flush_now(std::time::Duration::from_secs(2)) {
                log!("site icons not fully written at exit");
            }
            if !screenshot::flush_now(std::time::Duration::from_secs(2)) {
                log!("screenshot not fully written at exit");
            }
            *flow = ControlFlow::Exit;
        } else if let Some(due) = [
            app.persist.due,
            app.history.due,
            app.icons.due,
            app.downloads.due(std::time::Instant::now()),
            app.sleep_due,
            app.walk_due(std::time::Instant::now()),
        ]
        .into_iter()
        .flatten()
        .min()
        {
            // Wake up for the pending saves even if nothing else happens,
            // for the next tab to sleep, and for Ctrl's release.
            *flow = ControlFlow::WaitUntil(due);
        }
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::startup_error;
    use windows::core::HRESULT;

    fn webview2_error(code: u32) -> wry::Error {
        wry::Error::WebView2Error(webview2_com::Error::WindowsError(HRESULT(code as i32).into()))
    }

    #[test]
    fn profile_errors_get_their_own_message() {
        let (key, busy) = startup_error(&webview2_error(0x8007_00AA));
        assert_eq!(key, "startup.shutting-down");
        assert!(busy.starts_with("The previous Taser session has not fully closed yet"), "{busy}");
        let (key, other) = startup_error(&webview2_error(0x8007_139F));
        assert_eq!(key, "startup.other-options");
        assert!(other.starts_with("Another version of Taser is running"), "{other}");
        assert!(!other.contains("not fully closed") && !other.contains("Runtime"), "{other}");
        let (key, missing) = startup_error(&webview2_error(0x8007_0002));
        assert_eq!(key, "startup.no-runtime");
        assert!(missing.contains("WebView2 Runtime must be installed"), "{missing}");
        let (_, io) = startup_error(&wry::Error::Io(std::io::Error::other("x")));
        assert!(io.contains("WebView2 Runtime must be installed"), "{io}");
    }
}
