//! "Open Taser when Windows starts" (the settings tab): Taser's value under
//! the user's `Run` key. The registry is the truth, so nothing is kept in a
//! profile file. Windows can turn such an entry off (Task Manager, or
//! Settings > Apps > Startup), which it records under
//! `Explorer\StartupApproved\Run`: Taser shows that and never writes there.
//! Setup includes this file as well, to take the value away when it
//! uninstalls.

use std::io;
use std::path::Path;

/// The name of the value, in both keys.
#[cfg(windows)]
const NAME: &str = "Taser";
/// Windows runs no longer command than this from a `Run` value.
const MAX_COMMAND: usize = 260;

/// The two keys, under `HKCU\<base>`.
#[derive(Debug, Clone)]
pub struct Keys {
    /// Kept so that a test's own keys can be removed.
    #[cfg(any(all(test, windows), feature = "selftest"))]
    base: String,
    run: String,
    approved: String,
}

impl Keys {
    pub fn under(base: &str) -> Self {
        let version = format!(r"{base}\Microsoft\Windows\CurrentVersion");
        Self {
            #[cfg(any(all(test, windows), feature = "selftest"))]
            base: base.to_string(),
            run: format!(r"{version}\Run"),
            approved: format!(r"{version}\Explorer\StartupApproved\Run"),
        }
    }

    /// Windows' own keys. A self-test build and a unit test get keys of
    /// their own that nothing runs from, so neither can leave Taser starting
    /// with Windows on the machine it ran on.
    pub fn current() -> Self {
        #[cfg(any(test, feature = "selftest"))]
        let base = format!(r"Software\TaserTest\{}", std::process::id());
        #[cfg(not(any(test, feature = "selftest")))]
        let base = "Software".to_string();
        Self::under(&base)
    }
}

/// What the settings page is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// No value.
    Off,
    /// The value starts this copy.
    On,
    /// It does, but the user turned the entry off in Windows.
    Blocked,
    /// The value starts something else: a copy elsewhere, or one that has
    /// moved since. Empty if the value is not a text.
    Elsewhere(String),
    Unreadable,
}

impl Status {
    /// The name the page knows it by.
    pub fn id(&self) -> &'static str {
        match self {
            Status::Off => "off",
            Status::On => "on",
            Status::Blocked => "blocked",
            Status::Elsewhere(_) => "elsewhere",
            Status::Unreadable => "unreadable",
        }
    }

    /// The program an `Elsewhere` value starts, else empty.
    pub fn other(&self) -> &str {
        match self {
            Status::Elsewhere(program) => program,
            Status::Off | Status::On | Status::Blocked | Status::Unreadable => "",
        }
    }
}

/// What the `Run` value holds.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(windows), expect(dead_code, reason = "only the registry code makes these"))]
enum Found {
    Missing,
    Command(String),
    /// Not a text, or a longer one than Windows would run.
    NotText,
}

/// The program a command line starts: the quoted part, or all of it (Taser
/// writes no arguments).
pub fn program_of(command: &str) -> &str {
    let command = command.trim();
    match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(rest),
        None => command,
    }
}

/// Whether two paths name one file, compared as Windows does: case aside.
/// (A short 8.3 name reads as another file.)
pub fn same_path(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The command that starts `exe`, or `None` if Windows would not run it.
fn command_for(exe: &str) -> Option<String> {
    let command = format!("\"{exe}\"");
    (!exe.is_empty() && !exe.contains('"') && command.encode_utf16().count() <= MAX_COMMAND).then_some(command)
}

/// `approved`: the first byte of the `StartupApproved` value, if there is
/// one. Windows sets its low bit when the user turns the entry off.
fn status_of(found: Found, approved: Option<u8>, exe: &str) -> Status {
    match found {
        Found::Missing => Status::Off,
        Found::NotText => Status::Elsewhere(String::new()),
        Found::Command(command) => {
            let program = program_of(&command);
            if !same_path(program, exe) {
                Status::Elsewhere(program.to_string())
            } else if approved.is_some_and(|b| b & 1 == 1) {
                Status::Blocked
            } else {
                Status::On
            }
        }
    }
}

/// The running program's path, if it is one that can be written as text.
pub fn this_exe() -> Option<String> {
    std::env::current_exe().ok()?.into_os_string().into_string().ok()
}

/// What the registry says about starting `exe` with Windows.
pub fn status(keys: &Keys, exe: &str) -> Status {
    match (imp::read_command(&keys.run), imp::read_approved(&keys.approved)) {
        (Ok(found), Ok(approved)) => status_of(found, approved, exe),
        _ => Status::Unreadable,
    }
}

/// The user's switch: writes the value for `exe`, or removes it. Windows'
/// own note that the entry is off stays as it is.
pub fn set(keys: &Keys, exe: &str, on: bool) -> io::Result<()> {
    if !on {
        // This copy's value alone: whatever else is under the name is not
        // the switch's to remove.
        return match status(keys, exe) {
            Status::On | Status::Blocked => imp::delete_value(&keys.run),
            Status::Off | Status::Elsewhere(_) => Ok(()),
            Status::Unreadable => Err(io::Error::other("the Run value could not be read")),
        };
    }
    let command = command_for(exe).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidFilename))?;
    imp::write_command(&keys.run, &command)
}

/// Setup's uninstall of `exe`, asked while that file is still there: takes
/// the value and Windows' note about it away if the value starts it. A value
/// that starts anything else, a file that is gone included, stays with its
/// note.
#[allow(dead_code)] // Setup's (installer/src/install.rs), not Taser's.
pub fn remove(keys: &Keys, exe: &Path) -> io::Result<()> {
    let Found::Command(command) = imp::read_command(&keys.run)? else { return Ok(()) };
    if !is_program(program_of(&command), exe) {
        return Ok(());
    }
    imp::delete_value(&keys.run)?;
    imp::delete_value(&keys.approved)
}

/// Whether `program` is `exe`: the same text, or another spelling of the same
/// file, which only the disk can tell. A network path is not gone to look at.
fn is_program(program: &str, exe: &Path) -> bool {
    exe.to_str().is_some_and(|exe| same_path(program, exe))
        || (!program.starts_with(r"\\")
            && matches!((std::fs::canonicalize(program), std::fs::canonicalize(exe)), (Ok(a), Ok(b)) if a == b))
}

/// The self-test's and the unit tests' keys, gone.
#[cfg(any(all(test, windows), feature = "selftest"))]
pub fn delete_test_keys(keys: &Keys) -> io::Result<()> {
    assert!(keys.base.starts_with(r"Software\TaserTest\"), "not a test's key: {}", keys.base);
    imp::delete_tree(&keys.base)?;
    // The parent goes too once no other run has keys under it.
    imp::delete_empty_key(r"Software\TaserTest");
    Ok(())
}

/// What Task Manager does to a test's entry (`first` 3: off, 2: on).
#[cfg(any(all(test, windows), feature = "selftest"))]
pub fn set_test_approval(keys: &Keys, first: u8) -> io::Result<()> {
    assert!(keys.base.starts_with(r"Software\TaserTest\"), "not a test's key: {}", keys.base);
    let mut value = [0u8; 12];
    value[0] = first;
    imp::write_binary(&keys.approved, &value)
}

#[cfg(windows)]
mod imp {
    use super::{Found, MAX_COMMAND, NAME, io};
    use windows::Win32::Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE, WIN32_ERROR,
    };
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_BINARY, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::HSTRING;

    fn os_error(e: WIN32_ERROR) -> io::Error {
        io::Error::from_raw_os_error(e.0 as i32)
    }

    pub fn read_command(key: &str) -> io::Result<Found> {
        // Room for the longest command and its NUL; a longer one is not ours.
        let mut buf = [0u16; MAX_COMMAND + 1];
        let mut bytes = size_of_val(&buf) as u32;
        // SAFETY: both names are NUL-terminated HSTRINGs that outlive the
        // call; `bytes` is the size of `buf`, which the call writes no
        // further than.
        let e = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(NAME),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        match e {
            ERROR_SUCCESS => {
                let text = buf.get(..bytes as usize / 2).unwrap_or(&buf);
                let text = text.split(|&c| c == 0).next().unwrap_or_default();
                Ok(Found::Command(String::from_utf16_lossy(text)))
            }
            ERROR_FILE_NOT_FOUND => Ok(Found::Missing),
            ERROR_UNSUPPORTED_TYPE | ERROR_MORE_DATA => Ok(Found::NotText),
            e => Err(os_error(e)),
        }
    }

    /// The first byte of the binary value; `None` if there is no such value.
    pub fn read_approved(key: &str) -> io::Result<Option<u8>> {
        let mut buf = [0u8; 64];
        let mut bytes = buf.len() as u32;
        // SAFETY: as in `read_command`.
        let e = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(NAME),
                RRF_RT_REG_BINARY,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        match e {
            ERROR_SUCCESS => Ok((bytes > 0).then_some(buf[0])),
            // Not the few bytes Windows writes there: not understood, so
            // not "turned off".
            ERROR_FILE_NOT_FOUND | ERROR_UNSUPPORTED_TYPE | ERROR_MORE_DATA => Ok(None),
            e => Err(os_error(e)),
        }
    }

    fn write(key: &str, kind: u32, data: &[u8]) -> io::Result<()> {
        let len = u32::try_from(data.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: both names are HSTRINGs that outlive the call, and `data`
        // is `len` bytes long.
        let e = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(NAME),
                kind,
                Some(data.as_ptr().cast()),
                len,
            )
        };
        if e == ERROR_SUCCESS { Ok(()) } else { Err(os_error(e)) }
    }

    /// Writes the value as a text, creating the key if needed.
    pub fn write_command(key: &str, command: &str) -> io::Result<()> {
        let data: Vec<u8> = command.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        write(key, REG_SZ.0, &data)
    }

    #[cfg(any(all(test, windows), feature = "selftest"))]
    pub fn write_binary(key: &str, data: &[u8]) -> io::Result<()> {
        write(key, windows::Win32::System::Registry::REG_BINARY.0, data)
    }

    /// Removes the value; a missing one is fine.
    pub fn delete_value(key: &str) -> io::Result<()> {
        // SAFETY: both names are HSTRINGs that outlive the call.
        let e = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(NAME)) };
        if e == ERROR_SUCCESS || e == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(os_error(e)) }
    }

    #[cfg(any(all(test, windows), feature = "selftest"))]
    pub fn delete_tree(key: &str) -> io::Result<()> {
        use windows::Win32::System::Registry::RegDeleteTreeW;
        // SAFETY: the name is an HSTRING that outlives the call.
        let e = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
        if e == ERROR_SUCCESS || e == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(os_error(e)) }
    }

    /// Removes a key that has no subkeys; one that has stays.
    #[cfg(any(all(test, windows), feature = "selftest"))]
    pub fn delete_empty_key(key: &str) {
        use windows::Win32::System::Registry::RegDeleteKeyW;
        // SAFETY: the name is an HSTRING that outlives the call.
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    }
}

/// Elsewhere there is no registry: the switch reads as unreadable.
#[cfg(not(windows))]
mod imp {
    use super::{Found, io};

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }
    pub fn read_command(_: &str) -> io::Result<Found> {
        unsupported()
    }
    pub fn read_approved(_: &str) -> io::Result<Option<u8>> {
        unsupported()
    }
    pub fn write_command(_: &str, _: &str) -> io::Result<()> {
        unsupported()
    }
    #[cfg(any(all(test, windows), feature = "selftest"))]
    pub fn write_binary(_: &str, _: &[u8]) -> io::Result<()> {
        unsupported()
    }
    pub fn delete_value(_: &str) -> io::Result<()> {
        unsupported()
    }
    #[cfg(any(all(test, windows), feature = "selftest"))]
    pub fn delete_tree(_: &str) -> io::Result<()> {
        unsupported()
    }
    #[cfg(any(all(test, windows), feature = "selftest"))]
    pub fn delete_empty_key(_: &str) {}
}

// The paths here are Windows'.
#[cfg(all(test, windows))]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Program Files\Taser\taser.exe";

    /// The tests with keys of their own take turns: each removes the parent
    /// key when it is empty, which another could be writing under just then.
    static REGISTRY: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn a_command_quotes_the_path_and_reads_back() {
        let command = command_for(EXE).unwrap();
        assert_eq!(command, r#""C:\Program Files\Taser\taser.exe""#);
        assert_eq!(program_of(&command), EXE);
        assert_eq!(program_of(EXE), EXE);
        assert_eq!(program_of(r#" "C:\a b.exe" --x "y" "#), r"C:\a b.exe");
        assert_eq!(command_for(""), None);
        assert_eq!(command_for(r#"C:\a".exe"#), None);
        assert_eq!(command_for(&"a".repeat(MAX_COMMAND - 2)).map(|c| c.len()), Some(MAX_COMMAND));
        assert_eq!(command_for(&"a".repeat(MAX_COMMAND - 1)), None);
    }

    #[test]
    fn the_status_is_what_the_registry_holds() {
        let ours = || Found::Command(format!("\"{}\"", EXE.to_uppercase()));
        assert_eq!(status_of(Found::Missing, Some(3), EXE), Status::Off);
        assert_eq!(status_of(ours(), None, EXE), Status::On);
        assert_eq!(status_of(ours(), Some(2), EXE), Status::On);
        assert_eq!(status_of(ours(), Some(6), EXE), Status::On);
        assert_eq!(status_of(ours(), Some(3), EXE), Status::Blocked);
        assert_eq!(status_of(ours(), Some(7), EXE), Status::Blocked);
        let moved = Found::Command(r#""D:\old\taser.exe""#.to_string());
        assert_eq!(status_of(moved, Some(3), EXE), Status::Elsewhere(r"D:\old\taser.exe".to_string()));
        assert_eq!(status_of(Found::NotText, None, EXE), Status::Elsewhere(String::new()));
    }

    /// Real registry calls, in keys of this test's own that are removed.
    #[test]
    fn the_switch_round_trips_and_uninstall_takes_it_away() {
        let _turn = REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let keys = Keys::under(&format!(r"Software\TaserTest\unit-{}", std::process::id()));
        delete_test_keys(&keys).unwrap();
        let exe = this_exe().unwrap();
        assert_eq!(status(&keys, &exe), Status::Off);
        set(&keys, &exe, false).unwrap();
        set(&keys, &exe, true).unwrap();
        assert_eq!(status(&keys, &exe), Status::On);
        assert_eq!(imp::read_command(&keys.run).unwrap(), Found::Command(format!("\"{exe}\"")));
        // Task Manager's switch is seen, and neither switching nor writing again undoes it.
        set_test_approval(&keys, 3).unwrap();
        assert_eq!(status(&keys, &exe), Status::Blocked);
        set(&keys, &exe, false).unwrap();
        assert_eq!(status(&keys, &exe), Status::Off);
        set(&keys, &exe, true).unwrap();
        assert_eq!(status(&keys, &exe), Status::Blocked);
        // Another copy's uninstall leaves the entry; this one's takes both.
        remove(&keys, Path::new(r"C:\gone\taser.exe")).unwrap();
        assert_eq!(status(&keys, &exe), Status::Blocked);
        remove(&keys, Path::new(&exe)).unwrap();
        assert_eq!(status(&keys, &exe), Status::Off);
        assert_eq!(imp::read_approved(&keys.approved).unwrap(), None);
        // A value of another type, or an over-long one, is not ours and is not read.
        imp::write_binary(&keys.run, &[1, 2, 3]).unwrap();
        assert_eq!(status(&keys, &exe), Status::Elsewhere(String::new()));
        imp::write_command(&keys.run, &"a".repeat(MAX_COMMAND * 2)).unwrap();
        assert_eq!(status(&keys, &exe), Status::Elsewhere(String::new()));
        delete_test_keys(&keys).unwrap();
    }

    #[test]
    fn off_and_uninstall_leave_a_value_that_is_not_this_copy() {
        let _turn = REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let keys = Keys::under(&format!(r"Software\TaserTest\unit-other-{}", std::process::id()));
        delete_test_keys(&keys).unwrap();
        let exe = this_exe().unwrap();
        let here = Path::new(&exe);
        // A file that is there, one that is not, and a value of another type.
        let there = std::env::var("ComSpec").unwrap();
        for other in [there.as_str(), r"C:\gone\taser.exe"] {
            set(&keys, other, true).unwrap();
            set_test_approval(&keys, 3).unwrap();
            set(&keys, &exe, false).unwrap();
            remove(&keys, here).unwrap();
            assert_eq!(status(&keys, &exe), Status::Elsewhere(other.to_string()));
            assert_eq!(imp::read_approved(&keys.approved).unwrap(), Some(3));
        }
        imp::write_binary(&keys.run, &[1, 2, 3]).unwrap();
        set(&keys, &exe, false).unwrap();
        remove(&keys, here).unwrap();
        assert_eq!(status(&keys, &exe), Status::Elsewhere(String::new()));
        // Another spelling of this file is this file.
        let dir = here.parent().unwrap().to_str().unwrap();
        let name = here.file_name().unwrap().to_str().unwrap();
        imp::write_command(&keys.run, &format!(r#""{dir}\.\{name}""#)).unwrap();
        remove(&keys, here).unwrap();
        assert_eq!(imp::read_command(&keys.run).unwrap(), Found::Missing);
        delete_test_keys(&keys).unwrap();
    }

    #[test]
    fn a_note_that_is_not_understood_does_not_turn_the_entry_off() {
        let _turn = REGISTRY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let keys = Keys::under(&format!(r"Software\TaserTest\unit-note-{}", std::process::id()));
        delete_test_keys(&keys).unwrap();
        let exe = this_exe().unwrap();
        set(&keys, &exe, true).unwrap();
        // Of another type, then longer than what is read.
        imp::write_command(&keys.approved, "3").unwrap();
        assert_eq!(status(&keys, &exe), Status::On);
        imp::write_binary(&keys.approved, &[3; 100]).unwrap();
        assert_eq!(status(&keys, &exe), Status::On);
        set(&keys, &exe, false).unwrap();
        assert_eq!(status(&keys, &exe), Status::Off);
        delete_test_keys(&keys).unwrap();
    }
}
