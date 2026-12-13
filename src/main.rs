// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// First: its `log!` macro is used by every module below.
#[macro_use]
mod log;
mod app;
mod bookmarks;
mod bookmarks_html;
mod commands;
mod crx;
mod cws;
mod downloads;
mod error_page;
mod exit_clear;
mod ext_ui;
mod extensions;
mod firstrun;
mod history;
mod i18n;
mod instance;
mod menu;
mod native;
mod net;
mod newtab;
mod overlay;
mod page_tools;
mod policy;
mod popup;
mod privacy;
#[cfg(feature = "selftest")]
mod selftest;
mod session;
mod settings;
mod site_info;
mod store;
mod strip;
mod tabs;
#[cfg(feature = "selftest")]
mod testhosts;
mod timing;
mod ui;
mod update;
mod url;
mod url_clean;
mod webstore;
mod win;

use app::{App, UserEvent};
use std::path::Path;
use tabs::Placement;
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder};
use tao::window::WindowBuilder;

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
        Some(instance::Start::HandedOver) => return,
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
        #[cfg(feature = "selftest")]
        testhosts::finish();
        if !timing::quit_when_ready() {
            native::fatal(&startup_error_message(&e));
        }
        std::process::exit(1);
    }
}

/// Startup failure dialog text.
fn startup_error_message(e: &wry::Error) -> String {
    match native::profile_busy(e) {
        Some(native::ProfileBusy::ShuttingDown) => i18n::t("startup.shutting-down").to_string(),
        Some(native::ProfileBusy::OtherOptions) => i18n::t("startup.other-options").to_string(),
        None => i18n::tf("startup.no-runtime", &[("error", &e.to_string())]),
    }
}

/// The monitors now attached, the primary first.
fn monitors(event_loop: &EventLoop<UserEvent>) -> Vec<session::Rect> {
    let rect = |m: &tao::monitor::MonitorHandle| {
        let (p, s) = (m.position(), m.size());
        session::Rect { x: p.x, y: p.y, w: s.width as i32, h: s.height as i32 }
    };
    let primary = event_loop.primary_monitor().map(|m| rect(&m));
    let mut all: Vec<_> = event_loop.available_monitors().map(|m| rect(&m)).collect();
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

fn run(dir: Option<&Path>, arg: Option<&str>) -> wry::Result<()> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    if let Some(dir) = dir
        && let Err(e) = instance::listen(dir, event_loop.create_proxy())
    {
        log!("later starts cannot reach this one: {e}");
    }
    #[cfg(feature = "selftest")]
    selftest::prepare_profile(dir);
    let (persist, saved_tabs, saved_window) = session::Persist::open(dir);
    // Read before the window and the UI are made: both are made light or
    // dark as it says.
    let settings = settings::State::open(dir);

    // Where the window opens, kept as its last normal rect (see `session::track_window`).
    let mut placement = saved_window;
    let mut builder = WindowBuilder::new()
        .with_title("Taser")
        .with_min_inner_size(LogicalSize::new(570.0, 240.0))
        .with_decorations(false)
        .with_theme(settings.value.appearance.window_theme());
    // The last session's place, moved onto a monitor that is still there.
    builder = if saved_window.is_set() {
        let r = session::place(saved_window.rect(), &monitors(&event_loop));
        placement = session::WindowState { x: r.x, y: r.y, width: r.w as u32, height: r.h as u32, ..saved_window };
        builder
            .with_position(PhysicalPosition::new(r.x, r.y))
            .with_inner_size(PhysicalSize::new(r.w as u32, r.h as u32))
            .with_maximized(saved_window.maximized)
    } else {
        builder.with_inner_size(LogicalSize::new(1200.0, 800.0))
    };
    #[cfg(windows)]
    {
        use tao::platform::windows::WindowBuilderExtWindows;
        // Keeps the native shadow and the invisible left/right/bottom resize
        // borders; the top edge is handled by the UI strip.
        builder = builder.with_undecorated_shadow(true);
        let scale = event_loop.primary_monitor().map_or(1.0, |m| m.scale_factor());
        // Caption/Alt+Tab (small) and taskbar (big) icons.
        builder = builder.with_window_icon(icon(16.0, scale)).with_taskbar_icon(icon(32.0, scale));
    }
    // Created hidden so the first frame already has the theme's background.
    let window =
        builder.with_visible(false).build(&event_loop).map_err(|e| wry::Error::Io(std::io::Error::other(e)))?;
    window.set_background_color(Some(app::background(window.theme())));
    window.set_visible(true);
    timing::mark("window-shown");

    let mut app = App::new(window, event_loop.create_proxy())?;
    app.win_mut().placement = placement;
    app.persist = persist;
    // Nothing read yet: that waits until the UI is up (see `history`).
    app.history = history::History::new(dir);
    app.bookmarks = bookmarks::Bookmarks::new(dir);
    app.settings = settings;
    app.extensions = extensions::Extensions::open(dir);
    app.update = update::State::open(dir);
    session::track_window(&mut app);
    timing::mark("ui-webview-created");

    // What clearing at quit left undone (a crash, say), before any page
    // loads; with history cleared the last session's tabs go with it.
    let forget_tabs = exit_clear::at_start(&mut app);

    // The last session's tabs (only the active one loads now), then the
    // address given on the command line in a new tab; else one blank tab
    // (or the home page, as the settings ask).
    let restored = if forget_tabs { None } else { session::restore(&mut app, &saved_tabs) };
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
    // The download folder is the content profile's: set through a tab.
    settings::apply(&mut app);
    timing::mark("first-tab-created");

    #[cfg(feature = "selftest")]
    selftest::start(event_loop.create_proxy());
    // The daily extension update check and Taser's own (the self-test
    // sends its ticks, and Taser's check never asks from it).
    #[cfg(not(feature = "selftest"))]
    webstore::start_update_timer(event_loop.create_proxy());

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {}
            Event::UserEvent(ev) => app.handle(ev),
            // A window event is for the window it names; one that is not ours
            // (it closed meanwhile) falls to the last arm and is dropped.
            Event::WindowEvent { window_id, event, .. } if app.select_window(window_id) => match event {
                WindowEvent::CloseRequested => app.quit = true,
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
                WindowEvent::Focused(false) => {
                    overlay::on_window_unfocused(&mut app);
                    popup::on_window_unfocused(&mut app);
                }
                WindowEvent::ThemeChanged(theme) => app.on_theme(theme),
                _ => {}
            },
            Event::MainEventsCleared => app.flush(),
            Event::LoopDestroyed => {
                // However the run ended, the keys do not stay.
                #[cfg(feature = "selftest")]
                testhosts::finish();
                if let Some(message) = app.fatal.take() {
                    app.win().window.set_visible(false);
                    if !timing::quit_when_ready() {
                        native::fatal(message);
                    }
                }
            }
            _ => {}
        }
        if app.quit {
            // An update under way stops; its download is not run.
            update::page::on_quit(&mut app);
            // Last save, while every tab is still there.
            session::save_at_exit(&mut app);
            exit_clear::at_exit(&mut app);
            if !app.history.flush_now(std::time::Duration::from_secs(2)) {
                log!("history not fully written at exit");
            }
            *flow = ControlFlow::Exit;
        } else if let Some(due) =
            [app.persist.due, app.history.due, app.downloads.due(std::time::Instant::now())].into_iter().flatten().min()
        {
            // Wake up for the pending saves even if nothing else happens.
            *flow = ControlFlow::WaitUntil(due);
        }
    });
}

#[cfg(all(test, windows))]
mod tests {
    use super::startup_error_message;
    use windows::core::HRESULT;

    fn webview2_error(code: u32) -> wry::Error {
        wry::Error::WebView2Error(webview2_com::Error::WindowsError(HRESULT(code as i32).into()))
    }

    #[test]
    fn profile_errors_get_their_own_message() {
        let busy = startup_error_message(&webview2_error(0x8007_00AA));
        assert!(busy.starts_with("The previous Taser session has not fully closed yet"), "{busy}");
        let other = startup_error_message(&webview2_error(0x8007_139F));
        assert!(other.starts_with("Another version of Taser is running"), "{other}");
        assert!(!other.contains("not fully closed") && !other.contains("Runtime"), "{other}");
        let missing = startup_error_message(&webview2_error(0x8007_0002));
        assert!(missing.contains("WebView2 Runtime must be installed"), "{missing}");
        let io = startup_error_message(&wry::Error::Io(std::io::Error::other("x")));
        assert!(io.contains("WebView2 Runtime must be installed"), "{io}");
    }
}
