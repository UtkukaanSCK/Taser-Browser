//! "Make Taser the default browser" (the settings tab). Windows lets only the
//! user choose a default, so the button opens its Default apps page at the
//! entry Setup registers (`installer/src/install.rs`). What the page says
//! comes from that registration and from Windows' current default. Both are
//! only read: Taser writes neither.

use crate::autostart;

/// Default apps, at Taser's entry (`installer/src/wizard.rs` opens the same).
/// Fixed: no page or setting names an address to open.
pub const DEFAULT_APPS: &str = "ms-settings:defaultapps?registeredAppUser=Taser";
/// Taser's name in `RegisteredApplications`, the one `DEFAULT_APPS` asks for.
const REGISTERED_NAME: &str = "Taser";
/// The ProgID Setup gives http and https links.
const PROG_ID: &str = "TaserURL";

/// What the settings page is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Windows opens http and https links with Taser.
    Default,
    /// Registered for this copy, and not known to be the default.
    Registered,
    /// The registration starts another copy. Empty if it could not be read as
    /// a text.
    Elsewhere(String),
    /// Windows has no entry for Taser (a portable copy), so there is nothing
    /// to choose there.
    Unregistered,
    Unreadable,
}

impl Status {
    /// The name the page knows it by.
    pub fn id(&self) -> &'static str {
        match self {
            Status::Default => "default",
            Status::Registered => "registered",
            Status::Elsewhere(_) => "elsewhere",
            Status::Unregistered => "unregistered",
            Status::Unreadable => "unreadable",
        }
    }

    /// The program an `Elsewhere` registration starts, else empty.
    pub fn other(&self) -> &str {
        match self {
            Status::Elsewhere(program) => program,
            Status::Default | Status::Registered | Status::Unregistered | Status::Unreadable => "",
        }
    }
}

/// `registered`: whether `RegisteredApplications` names Taser. `command`:
/// what its browser entry starts. `defaults`: the ProgIDs Windows opens http
/// and https with (`None`: it did not say). `exe`: this program.
fn status_of(registered: bool, command: Option<&str>, defaults: [Option<&str>; 2], exe: &str) -> Status {
    let Some(command) = command.filter(|_| registered) else { return Status::Unregistered };
    let program = autostart::program_of(command);
    if !autostart::same_path(program, exe) {
        Status::Elsewhere(program.to_string())
    } else if defaults.iter().all(|d| d.is_some_and(|d| d.eq_ignore_ascii_case(PROG_ID))) {
        Status::Default
    } else {
        Status::Registered
    }
}

/// Where the registration is read, under `HKCU`. A self-test build and a unit
/// test look under keys of their own, which hold none: what they see does not
/// depend on what is installed on the machine.
fn base() -> String {
    #[cfg(any(test, feature = "selftest"))]
    let base = format!(r"Software\TaserTest\{}", std::process::id());
    #[cfg(not(any(test, feature = "selftest")))]
    let base = "Software".to_string();
    base
}

/// The state a self-test step asks the page to be told, instead of the
/// registry's.
#[cfg(feature = "selftest")]
pub static SELFTEST_STATUS: std::sync::Mutex<Option<Status>> = std::sync::Mutex::new(None);

/// What a self-test build or a unit test was asked to open: it records the
/// address and never opens it.
#[cfg(any(test, feature = "selftest"))]
pub static OPENED: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());

/// What Windows says about Taser now. On the UI thread (it asks COM).
pub fn status() -> Status {
    #[cfg(feature = "selftest")]
    if let Some(status) = SELFTEST_STATUS.lock().ok().and_then(|s| s.clone()) {
        return status;
    }
    let base = base();
    let registered = imp::read_text(&format!(r"{base}\RegisteredApplications"), Some(REGISTERED_NAME));
    let command = imp::read_text(&format!(r"{base}\Clients\StartMenuInternet\Taser\shell\open\command"), None);
    let (Some(exe), Ok(registered), Ok(command)) = (autostart::this_exe(), registered, command) else {
        return Status::Unreadable;
    };
    let [http, https] = ["http", "https"].map(imp::current_default);
    status_of(registered.is_some(), command.as_deref(), [http.as_deref(), https.as_deref()], &exe)
}

/// Opens Windows' Default apps page at Taser's entry; `false` if Windows
/// would not.
pub fn open_default_apps() -> bool {
    #[cfg(any(test, feature = "selftest"))]
    {
        OPENED.lock().is_ok_and(|mut opened| {
            opened.push(DEFAULT_APPS);
            true
        })
    }
    #[cfg(not(any(test, feature = "selftest")))]
    imp::open(DEFAULT_APPS)
}

#[cfg(windows)]
mod imp {
    use std::io;
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, ERROR_UNSUPPORTED_TYPE};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows::Win32::UI::Shell::{
        AL_EFFECTIVE, AT_URLPROTOCOL, ApplicationAssociationRegistration, IApplicationAssociationRegistration,
    };
    use windows::core::{HSTRING, PCWSTR};

    /// Room for a quoted path of the usual longest length, and its NUL.
    const MAX_VALUE: usize = 520;

    /// The text of value `name` (`None`: the key's default value) of
    /// `HKCU\key`; `None` if there is no such value, empty if it is not a text
    /// that fits.
    pub fn read_text(key: &str, name: Option<&str>) -> io::Result<Option<String>> {
        let mut buf = [0u16; MAX_VALUE];
        let mut bytes = size_of_val(&buf) as u32;
        let name = name.map(HSTRING::from);
        let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
        // SAFETY: the key and the value name are NUL-terminated (a null name
        // is the default value) and their HSTRINGs outlive the call; `bytes`
        // is the size of `buf`, which the call writes no further than.
        let e = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                name,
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
                Ok(Some(String::from_utf16_lossy(text)))
            }
            ERROR_FILE_NOT_FOUND => Ok(None),
            ERROR_UNSUPPORTED_TYPE | ERROR_MORE_DATA => Ok(Some(String::new())),
            e => Err(io::Error::from_raw_os_error(e.0 as i32)),
        }
    }

    /// The ProgID Windows opens `scheme` links with now, or `None` if it does
    /// not say.
    pub fn current_default(scheme: &str) -> Option<String> {
        // SAFETY: a plain creation of an in-process COM object; on a thread
        // without COM it fails with an error.
        let registration: IApplicationAssociationRegistration =
            unsafe { CoCreateInstance(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER) }.ok()?;
        // SAFETY: the HSTRING is NUL-terminated and outlives the call.
        let found =
            unsafe { registration.QueryCurrentDefault(&HSTRING::from(scheme), AT_URLPROTOCOL, AL_EFFECTIVE) }.ok()?;
        // SAFETY: on success `found` is a NUL-terminated string of ours.
        let text = unsafe { found.to_string() }.ok();
        // SAFETY: it came from `CoTaskMemAlloc`, is freed once, and `text` is
        // a copy.
        unsafe { CoTaskMemFree(Some(found.0.cast_const().cast())) };
        text
    }

    /// Hands `address`, this module's own constant, to the shell.
    #[cfg(not(any(test, feature = "selftest")))]
    pub fn open(address: &'static str) -> bool {
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use windows::core::w;
        // SAFETY: the verb and the HSTRING are NUL-terminated and outlive the
        // call; no window, parameters or folder.
        let r = unsafe {
            ShellExecuteW(None, w!("open"), &HSTRING::from(address), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
        };
        // "If the function succeeds, it returns a value greater than 32."
        r.0 as usize > 32
    }
}

/// Elsewhere there is nothing to ask: the page reads as unreadable.
#[cfg(not(windows))]
mod imp {
    use std::io;

    pub fn read_text(_: &str, _: Option<&str>) -> io::Result<Option<String>> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    pub fn current_default(_: &str) -> Option<String> {
        None
    }

    #[cfg(not(any(test, feature = "selftest")))]
    pub fn open(_: &'static str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Users\a\AppData\Local\Programs\Taser\taser.exe";
    const COMMAND: &str = r#""C:\Users\a\AppData\Local\Programs\Taser\taser.exe""#;
    const OURS: [Option<&str>; 2] = [Some("TaserURL"), Some("taserurl")];

    #[test]
    fn a_copy_windows_does_not_know_is_unregistered() {
        for (registered, command) in [(false, None), (false, Some(COMMAND)), (true, None)] {
            assert_eq!(status_of(registered, command, OURS, EXE), Status::Unregistered);
        }
    }

    #[test]
    fn another_copys_registration_is_named() {
        let other = r#""D:\Old\taser.exe""#;
        let status = status_of(true, Some(other), OURS, EXE);
        assert_eq!(status, Status::Elsewhere(r"D:\Old\taser.exe".into()));
        assert_eq!((status.id(), status.other()), ("elsewhere", r"D:\Old\taser.exe"));
        // A value that was not a text.
        assert_eq!(status_of(true, Some(""), OURS, EXE), Status::Elsewhere(String::new()));
    }

    #[test]
    fn default_is_said_only_when_both_schemes_are_taser() {
        let command = Some(COMMAND);
        assert_eq!(status_of(true, command, OURS, &EXE.to_uppercase()), Status::Default);
        for defaults in [
            [Some("TaserURL"), Some("ChromeHTML")],
            [Some("MSEdgeHTM"), Some("TaserURL")],
            [Some("TaserURL"), None],
            [None, None],
        ] {
            assert_eq!(status_of(true, command, defaults, EXE), Status::Registered, "{defaults:?}");
        }
    }

    #[test]
    fn the_address_asks_for_the_registered_name() {
        assert_eq!(DEFAULT_APPS, format!("ms-settings:defaultapps?registeredAppUser={REGISTERED_NAME}"));
    }

    /// Under the test's own keys there is no registration, whatever the
    /// machine has installed.
    #[test]
    #[cfg(windows)]
    fn the_tests_own_keys_hold_no_registration() {
        assert_eq!(status(), Status::Unregistered);
    }
}
