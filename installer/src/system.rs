//! The Windows calls setup needs: per-user registry keys (HKCU only),
//! shortcuts, known folders, message boxes, and whether Taser is running.

use crate::i18n;
use std::io;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, HANDLE, WIN32_ERROR,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    IPersistFile,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
    RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows::Win32::UI::Shell::{
    IShellLinkW, KNOWN_FOLDER_FLAG, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SHGetKnownFolderPath,
    ShellExecuteW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_YESNO,
    MESSAGEBOX_STYLE, MessageBoxW, SW_SHOWNORMAL,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, w};

/// Every key setup writes is under this one in HKCU. A self-test build
/// keeps them all in `HKCU\Software\TaserSelftest` instead.
#[cfg(not(feature = "selftest"))]
pub const REG_BASE: &str = "Software";
#[cfg(feature = "selftest")]
pub const REG_BASE: &str = r"Software\TaserSelftest\Software";

/// The self-test's whole registry tree, removed by its uninstall.
#[cfg(feature = "selftest")]
pub const SELFTEST_ROOT: &str = r"Software\TaserSelftest";

/// DLLs loaded by name while setup runs come from System32 only, not from
/// the folder setup.exe sits in (usually Downloads, where a page can drop
/// a file). The DLLs it imports are already held to System32 by the
/// /DEPENDENTLOADFLAG link flag (installer/build.rs); this covers the ones
/// Windows and WebView2 load later. A full path still loads as given.
pub fn system32_dlls_only() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// The user's Windows display language (`GetUserDefaultUILanguage`), as
/// Taser asks for it (`native::ui_language`). Not in a self-test build, which
/// says Windows is English (`i18n::windows_language`).
#[cfg(not(feature = "selftest"))]
pub fn ui_language() -> u16 {
    // SAFETY: no arguments, no pointers; it only reads the user's setting.
    unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() }
}

fn os_error(e: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(e.0 as i32)
}

/// A registry value.
pub enum Value<'a> {
    Str(&'a str),
    Dword(u32),
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

/// Sets value `name` (None: the key's default value) of `HKCU\key`,
/// creating the key as needed.
pub fn reg_set(key: &str, name: Option<&str>, value: Value) -> io::Result<()> {
    let mut hkey = HKEY::default();
    let e = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if e.is_err() {
        return Err(os_error(e));
    }
    let key = Key(hkey);
    let name = name.map(HSTRING::from);
    let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let (kind, data): (REG_VALUE_TYPE, Vec<u8>) = match value {
        Value::Str(s) => (REG_SZ, s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()),
        Value::Dword(d) => (REG_DWORD, d.to_le_bytes().to_vec()),
    };
    let e = unsafe { RegSetValueExW(key.0, name, None, kind, Some(&data)) };
    if e.is_err() { Err(os_error(e)) } else { Ok(()) }
}

/// A string value of `HKCU\key` (None for the default value).
#[cfg_attr(not(test), allow(dead_code))]
pub fn reg_get(key: &str, name: Option<&str>) -> Option<String> {
    let key = HSTRING::from(key);
    let name = name.map(HSTRING::from);
    let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
    let mut buf = vec![0u16; 2048];
    let mut bytes = (buf.len() * 2) as u32;
    let e = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if e.is_err() {
        return None;
    }
    let len = (bytes as usize / 2).min(buf.len());
    let s = &buf[..len];
    Some(String::from_utf16_lossy(s.strip_suffix(&[0]).unwrap_or(s)))
}

/// Whether `HKCU\key` exists.
pub fn reg_exists(key: &str) -> bool {
    let mut hkey = HKEY::default();
    let e = unsafe {
        windows::Win32::System::Registry::RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            None,
            KEY_READ,
            &mut hkey,
        )
    };
    if e.is_err() {
        return false;
    }
    drop(Key(hkey));
    true
}

/// Removes `HKCU\key` with everything in it; a missing key is fine.
pub fn reg_delete_tree(key: &str) -> io::Result<()> {
    let e = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    if e.is_ok() || e == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(os_error(e)) }
}

/// Removes value `name` of `HKCU\key`; a missing one is fine.
pub fn reg_delete_value(key: &str, name: &str) -> io::Result<()> {
    let e = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
    if e.is_ok() || e == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(os_error(e)) }
}

/// Tells Explorer and Default apps that associations changed.
#[cfg_attr(feature = "selftest", allow(dead_code))]
pub fn notify_associations_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// A known folder (Desktop, Start menu Programs, System) of the current
/// user.
pub fn known_folder(id: &GUID) -> Option<PathBuf> {
    let p = unsafe { SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None) }.ok()?;
    let path = unsafe { p.to_string() }.ok().map(PathBuf::from);
    unsafe { CoTaskMemFree(Some(p.0 as *const _)) };
    path
}

/// COM for this thread, while it lives (shortcuts need it).
pub struct Com(bool);

impl Com {
    pub fn init() -> Self {
        Com(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

/// Writes a shortcut at `link` to `target` (needs `Com` on this thread).
pub fn create_shortcut(link: &Path, target: &Path, description: &str) -> io::Result<()> {
    let to_io = |e: windows::core::Error| io::Error::other(e.message());
    if let Some(dir) = link.parent() {
        std::fs::create_dir_all(dir)?;
    }
    unsafe {
        let shell_link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(to_io)?;
        shell_link.SetPath(&HSTRING::from(target)).map_err(to_io)?;
        if let Some(dir) = target.parent() {
            shell_link.SetWorkingDirectory(&HSTRING::from(dir)).map_err(to_io)?;
        }
        shell_link.SetDescription(&HSTRING::from(description)).map_err(to_io)?;
        shell_link.SetIconLocation(&HSTRING::from(target), 0).map_err(to_io)?;
        let file: IPersistFile = shell_link.cast().map_err(to_io)?;
        file.Save(&HSTRING::from(link), true).map_err(to_io)?;
    }
    Ok(())
}

/// Whether a Taser is running on `profile`: it holds the mutex
/// `Local\X-Browser-<profile_hash>` while it runs (taser's src/instance.rs).
pub fn taser_running(profile: &Path) -> bool {
    let name = HSTRING::from(format!("Local\\X-Browser-{}", crate::paths::profile_hash(profile)));
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) } {
        Ok(handle) => {
            let _ = unsafe { CloseHandle(handle) };
            true
        }
        // There, but not ours to open: still running.
        Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}

/// Held while setup runs, so two never install at once.
pub struct OneSetup(HANDLE);

impl Drop for OneSetup {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// None when another setup (or uninstaller) is running already.
pub fn single_instance() -> Option<OneSetup> {
    let name = if cfg!(feature = "selftest") { w!(r"Local\TaserSetupSelftest") } else { w!(r"Local\TaserSetup") };
    let handle = unsafe { CreateMutexW(None, false, name) }.ok()?;
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        let _ = unsafe { CloseHandle(handle) };
        return None;
    }
    Some(OneSetup(handle))
}

fn message(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    let (text, caption) = (HSTRING::from(text), HSTRING::from(i18n::t("app.title")));
    let r = unsafe { MessageBoxW(None, &text, &caption, style | MB_SETFOREGROUND) };
    r == IDYES
}

/// A yes/no question; `default_no` puts the focus on No.
pub fn ask(text: &str, default_no: bool) -> bool {
    let style = MB_YESNO | MB_ICONQUESTION;
    message(text, if default_no { style | MB_DEFBUTTON2 } else { style })
}

pub fn tell(text: &str) {
    message(text, MB_OK | MB_ICONINFORMATION);
}

pub fn tell_error(text: &str) {
    message(text, MB_OK | MB_ICONERROR);
}

/// Opens `target` (a file, a URL, an `ms-settings:` page) the way Explorer
/// would; false when Windows could not (no handler, blocked by policy).
pub fn open(target: &str) -> bool {
    let r = unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(target), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
    };
    // "If the function succeeds, it returns a value greater than 32."
    r.0 as usize > 32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_round_trip() {
        // A key of its own under HKCU\Software, removed again.
        let key = format!(r"Software\TaserSetupTest-{}", std::process::id());
        let sub = format!(r"{key}\a");
        let deep = format!(r"{key}\a\b");
        reg_set(&deep, Some("Name"), Value::Str("Taser \u{e7}")).unwrap();
        reg_set(&sub, None, Value::Str("default")).unwrap();
        reg_set(&sub, Some("Size"), Value::Dword(7)).unwrap();
        assert_eq!(reg_get(&deep, Some("Name")).as_deref(), Some("Taser \u{e7}"));
        assert_eq!(reg_get(&sub, None).as_deref(), Some("default"));
        assert_eq!(reg_get(&sub, Some("Size")), None, "a DWORD is not a string");
        reg_delete_value(&deep, "Name").unwrap();
        reg_delete_value(&deep, "Name").unwrap();
        assert_eq!(reg_get(&deep, Some("Name")), None);
        reg_delete_tree(&key).unwrap();
        assert!(!reg_exists(&key));
        reg_delete_tree(&key).unwrap();
    }

    #[test]
    fn known_folders_and_shortcuts() {
        use windows::Win32::UI::Shell::FOLDERID_Desktop;
        assert!(known_folder(&FOLDERID_Desktop).is_some_and(|d| d.is_absolute()));
        let dir = std::env::temp_dir().join(format!("taser-setup-link-{}", std::process::id()));
        let link = dir.join("sub").join("Taser.lnk");
        let _com = Com::init();
        let target = std::env::current_exe().unwrap();
        create_shortcut(&link, &target, "test").unwrap();
        assert!(std::fs::metadata(&link).unwrap().len() > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_taser_runs_on_a_made_up_profile() {
        assert!(!taser_running(Path::new(r"C:\no\such\profile\for\taser-setup")));
    }
}
