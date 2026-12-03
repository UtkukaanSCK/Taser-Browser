//! The uninstaller: `uninstall.exe --uninstall`, which "Installed apps"
//! runs. Asks first (unless quiet), removes what setup made, and keeps the
//! profile (bookmarks, history, settings) unless the user says to delete it.

use std::path::{Path, PathBuf};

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
/// Only when this is the installed uninstaller, and only for paths no `cmd`
/// quoting can be fooled by.
fn remove_self_later(paths: &Paths) {
    use std::os::windows::process::CommandExt;
    use windows::Win32::UI::Shell::FOLDERID_System;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let me = std::env::current_exe().ok();
    let uninstaller = paths.uninstaller();
    let is_installed_copy = me.as_deref().is_some_and(|me| install::same_file(me, &uninstaller));
    if !is_installed_copy {
        return;
    }
    let Some(system) = system::known_folder(&FOLDERID_System) else {
        return;
    };
    let Some((cmd, script)) = cleanup_command(&system, &uninstaller, &paths.dir) else {
        return;
    };
    let _ = std::process::Command::new(cmd)
        .arg("/d")
        .arg("/c")
        .raw_arg(script)
        .current_dir(&system)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

/// The `cmd` to start and its script. `cmd.exe` and `PING.EXE` are named by
/// their full path in the system folder: a bare name is looked up in the
/// current folder and on PATH first, where another program of that name
/// could be waiting. `None` when a path holds a character `cmd` would read
/// as syntax.
fn cleanup_command(system: &Path, file: &Path, dir: &Path) -> Option<(PathBuf, String)> {
    let (cmd, ping) = (system.join("cmd.exe"), system.join("PING.EXE"));
    let [ping, file, dir] = [ping.as_path(), file, dir].map(|p| p.display().to_string());
    if [&ping, &file, &dir].iter().any(|s| s.contains(['%', '"', '^', '&', '|', '<', '>', '!'])) {
        return None;
    }
    let script = format!(
        "for /l %i in (1,1,60) do @(\"{ping}\" -n 2 127.0.0.1 >nul & del /f /q \"{file}\" 2>nul & \
         if not exist \"{file}\" (rmdir \"{dir}\" 2>nul & exit))"
    );
    Some((cmd, script))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_runs_system_programs_by_full_path() {
        let system = Path::new(r"C:\Windows\System32");
        let file = Path::new(r"C:\Users\a\Taser\uninstall.exe");
        let dir = Path::new(r"C:\Users\a\Taser");
        let (cmd, script) = cleanup_command(system, file, dir).unwrap();
        assert_eq!(cmd, Path::new(r"C:\Windows\System32\cmd.exe"));
        assert!(script.contains(r#"@("C:\Windows\System32\PING.EXE" -n 2 "#), "{script}");
        assert!(script.contains(r#"del /f /q "C:\Users\a\Taser\uninstall.exe" "#), "{script}");
        assert!(script.contains(r#"(rmdir "C:\Users\a\Taser" "#), "{script}");
        for bad in [r"C:\100%", r"C:\a&b", r#"C:\a"b"#, r"C:\a!b"] {
            let bad = Path::new(bad);
            assert!(cleanup_command(bad, file, dir).is_none(), "{bad:?}");
            assert!(cleanup_command(system, bad, dir).is_none(), "{bad:?}");
            assert!(cleanup_command(system, file, bad).is_none(), "{bad:?}");
        }
    }
}
