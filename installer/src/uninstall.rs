//! The uninstaller: `uninstall.exe --uninstall`, which "Installed apps"
//! runs. Asks first (unless quiet), removes what setup made, and keeps the
//! profile (bookmarks, history, settings) unless the user says to delete it.

use crate::install;
use crate::paths::Paths;
use crate::system;

/// Removes Taser; the process exit code.
pub fn run(paths: &Paths, quiet: bool, delete_data: bool) -> i32 {
    if install::running(paths) {
        if !quiet {
            system::tell_error("Taser is open. Close it, then remove it again.");
        }
        return 3;
    }
    let delete_data = if quiet {
        delete_data
    } else {
        if !system::ask("Remove Taser from this computer?", false) {
            return 1;
        }
        system::ask(
            "Also delete your Taser data: bookmarks, history, saved sessions and settings?\n\n\
             Choose No to keep them for a later install.",
            true,
        )
    };
    let install::Removal { left, entry_gone } = install::uninstall(paths, delete_data);
    let code = if left.is_empty() {
        if !quiet {
            system::tell("Taser was removed.");
        }
        0
    } else {
        eprintln!("taser-setup: left behind:\n{}", left.join("\n"));
        if !quiet {
            system::tell_error(&format!("Taser was removed, but some parts could not be:\n\n{}", left.join("\n")));
        }
        4
    };
    // After the message: until it is closed, this process holds the file.
    // While the "Installed apps" entry stays, it runs this file: keep it.
    if entry_gone {
        remove_self_later(paths);
    }
    code
}

/// A running exe cannot delete itself: a hidden `cmd` tries to delete
/// uninstall.exe once a second, for up to a minute, until this process has
/// ended and the delete goes through; then it removes the folder if empty.
/// Only when this is the installed uninstaller, and only for a path no
/// `cmd` quoting can be fooled by.
fn remove_self_later(paths: &Paths) {
    let me = std::env::current_exe().ok();
    let uninstaller = paths.uninstaller();
    let is_installed_copy = me.as_deref().is_some_and(|me| install::same_file(me, &uninstaller));
    if !is_installed_copy {
        return;
    }
    let (file, dir) = (uninstaller.display().to_string(), paths.dir.display().to_string());
    if [&file, &dir].iter().any(|s| s.contains(['%', '"', '^', '&', '|', '<', '>', '!'])) {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = format!(
            "for /l %i in (1,1,60) do @(ping -n 2 127.0.0.1 >nul & del /f /q \"{file}\" 2>nul & \
             if not exist \"{file}\" (rmdir \"{dir}\" 2>nul & exit))"
        );
        let _ = std::process::Command::new("cmd")
            .arg("/d")
            .arg("/c")
            .raw_arg(script)
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}
