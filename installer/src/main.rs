//! taser-setup.exe: installs Taser for the current user, no administrator
//! rights. One file to download: it carries taser.exe, asks a few
//! questions in a small window (search engine, startup, appearance,
//! tracker blocking, shortcuts) and writes the answers into Taser's
//! settings.json. Installed, it copies itself as uninstall.exe, which
//! "Installed apps" runs to remove Taser. See docs/install.md.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// Taser's `log!` (src/log.rs), which the shared store module calls. Setup
/// keeps no log file: its lines go to stderr only.
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("taser: {}", format_args!($($arg)*))
    };
}

/// Taser's own code for its "open with Windows" value, for the uninstaller.
#[path = "../../src/autostart.rs"]
#[allow(dead_code)]
mod autostart;

#[path = "../../src/store.rs"]
#[allow(dead_code)]
mod store;

/// Taser's list of the browsers it can import from, for the import page.
#[path = "../../src/browsers.rs"]
#[allow(dead_code)]
mod browsers;

/// The build scripts' resource writer, here only for its unit tests.
#[cfg(test)]
#[path = "../../build/res.rs"]
#[allow(dead_code)]
mod res;

/// Where the build script looks for taser.exe, here only for its unit tests.
#[cfg(test)]
#[path = "../../build/exe_path.rs"]
#[allow(dead_code)]
mod exe_path;

mod choices;
mod cli;
mod i18n;
mod install;
mod page;
mod paths;
mod system;
mod uninstall;
mod wizard;

use cli::Mode;

fn main() {
    system::system32_dlls_only();
    std::process::exit(run());
}

fn run() -> i32 {
    // Before any text is shown or written: the language Taser was set to,
    // else Windows'.
    i18n::choose(store::data_dir().map(|d| d.join("settings.json")).as_deref());
    let uninstaller = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.eq_ignore_ascii_case(paths::UNINSTALLER)))
        .unwrap_or(false);
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let Some(mode) = cli::parse(&args, uninstaller) else {
        eprintln!(
            "usage: taser-setup [--quiet [--engine=duckduckgo|google|bing]]\n       \
             taser-setup --uninstall [--quiet] [--delete-data]"
        );
        return 2;
    };
    let quiet = !matches!(mode, Mode::Wizard | Mode::Uninstall { quiet: false, .. });
    let Some(paths) = paths::Paths::current() else {
        if !quiet {
            system::tell_error(i18n::t("error.no-app-data"));
        }
        return 5;
    };
    let Some(_one) = system::single_instance() else {
        if !quiet {
            system::tell(i18n::t("error.already-running"));
        }
        return 6;
    };
    match mode {
        Mode::Wizard => wizard::run(paths),
        Mode::QuietInstall { engine } => {
            let mut choices = install::current_choices(&paths);
            if let Some(e) = engine {
                choices.engine = e;
            }
            quiet_install(&paths, &choices)
        }
        Mode::Uninstall { quiet, delete_data } => uninstall::run(&paths, quiet, delete_data),
    }
}

fn quiet_install(paths: &paths::Paths, choices: &choices::Choices) -> i32 {
    match install::install(paths, choices, |_| {}) {
        Ok(_) => 0,
        Err(e) => {
            eprintln!("taser-setup: install failed: {e:?}");
            5
        }
    }
}
