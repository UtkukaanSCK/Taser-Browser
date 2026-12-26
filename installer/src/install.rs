//! Installing and removing Taser for the current user. No administrator
//! rights: files under `%LOCALAPPDATA%\Programs\Taser`, keys under HKCU.
//!
//! Install, in four steps (the wizard shows each):
//! 1. Files: taser.exe (inflated from the copy carried inside and checked)
//!    and this program as uninstall.exe, each written to a `.tmp` and
//!    renamed into place; then the "Installed apps" entry.
//! 2. Settings: the answers into settings.json (`choices::merge`).
//! 3. Shortcuts: desktop and Start menu, made or removed as chosen.
//! 4. Windows: the browser registration (or its removal) that lists Taser
//!    in Default apps.
//!
//! Only the files and the registry stop an install; settings and shortcuts
//! that cannot be done become a `Note`.
//!
//! An update is the same install over the old one: settings and the
//! profile stay, the answers start from what settings.json says.

use crate::autostart;
use crate::browsers;
use crate::choices::{self, Choices, Merge};
use crate::i18n;
use crate::paths::Paths;
use crate::store;
use crate::system::{self, REG_BASE, Value};
use serde::Serialize;
use std::path::Path;

/// taser.exe, zlib-compressed by build.rs (empty if it was not built).
const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/taser.z"));
/// No real taser.exe comes near this; a bigger one is not inflated.
const MAX_EXE_BYTES: usize = 64 << 20;
/// THIRD-PARTY-NOTICES.txt, zlib-compressed by build.rs.
const NOTICES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/notices.z"));
const MAX_NOTICES_BYTES: usize = 16 << 20;
const LICENSE: &str = include_str!("../../LICENSE");
/// The version being installed (the root Cargo.toml's).
pub const VERSION: &str = env!("TASER_VERSION");

/// The number of steps `install` reports (`progress` gets 0..STEPS).
pub const STEPS: usize = 4;

/// Why an install stopped. The wizard shows a sentence per code; the
/// detail is the system's own message, shown under it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "code", content = "detail", rename_all = "kebab-case")]
pub enum Failure {
    /// Taser is open (its profile's mutex, or its exe cannot be replaced).
    Running,
    /// The taser.exe inside this setup is missing or damaged.
    Damaged,
    Files(String),
    Registry(String),
}

/// Something an install that went through could not do; the Done page says
/// so. Shortcuts and settings are not worth leaving Taser half installed
/// (files in place, no "Installed apps" entry to remove them with).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "code", content = "detail", rename_all = "kebab-case")]
pub enum Note {
    /// settings.json was left as it is (`choices::Merge::Keep`'s reason),
    /// so the answers were not saved.
    SettingsKept(&'static str),
    /// settings.json could not be read or written: the system's message.
    SettingsFailed(String),
    /// A shortcut could not be made or removed: the system's message.
    Shortcut(String),
    /// The cleared uBlock Origin Lite box was not saved with the rest
    /// (after `SettingsKept` or `SettingsFailed`), so Taser's first start
    /// may still install it.
    UblockKept,
    /// The import answer was not saved with the rest, so Taser brings
    /// nothing over.
    ImportKept,
}

/// The notes for a settings.json that did not take the answers: `note`,
/// `Note::UblockKept` when the user had said no to uBlock Origin Lite and
/// `Note::ImportKept` when something was to be imported.
fn unsaved(c: &Choices, note: Note) -> impl Iterator<Item = Note> {
    let import = c.import.is_some() && (c.import_bookmarks || c.import_history || c.import_extensions);
    std::iter::once(note).chain((!c.ublock).then_some(Note::UblockKept)).chain(import.then_some(Note::ImportKept))
}

pub fn uninstall_key() -> String {
    format!(r"{REG_BASE}\Microsoft\Windows\CurrentVersion\Uninstall\Taser")
}

pub fn client_key() -> String {
    format!(r"{REG_BASE}\Clients\StartMenuInternet\Taser")
}

pub fn prog_id_key() -> String {
    format!(r"{REG_BASE}\Classes\TaserURL")
}

pub fn registered_apps_key() -> String {
    format!(r"{REG_BASE}\RegisteredApplications")
}

/// The name Taser has in `RegisteredApplications`, which Settings' Default
/// apps page takes (`ms-settings:defaultapps?registeredAppUser=Taser`).
pub const REGISTERED_NAME: &str = "Taser";

/// taser.exe from the payload, or None if it is missing or damaged (zlib's
/// Adler-32 checks every byte; the result must also be a PE file).
pub fn taser_exe() -> Option<Vec<u8>> {
    let exe = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(PAYLOAD, MAX_EXE_BYTES).ok()?;
    exe.starts_with(b"MZ").then_some(exe)
}

/// THIRD-PARTY-NOTICES.txt from the copy carried inside.
fn notices_text() -> Option<Vec<u8>> {
    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(NOTICES, MAX_NOTICES_BYTES).ok()
}

/// Whether a Taser is installed in `paths` already.
pub fn installed(paths: &Paths) -> bool {
    paths.exe().is_file()
}

/// Where an install starts: the answers settings.json holds and, over an
/// installed Taser, the shortcuts and registration as they are now (one the
/// user deleted is not made again).
pub fn current_choices(paths: &Paths) -> Choices {
    let mut c = Choices::from_settings_file(paths.settings().as_deref());
    if installed(paths) {
        let exists = |link: &Option<std::path::PathBuf>| link.as_deref().is_some_and(Path::exists);
        c.desktop = exists(&paths.desktop_link);
        c.start_menu = exists(&paths.start_menu_link);
        c.register = system::reg_exists(&client_key());
    }
    c
}

/// Whether a Taser runs on the profile setup writes to.
pub fn running(paths: &Paths) -> bool {
    paths.profile.as_deref().is_some_and(system::taser_running)
}

fn file_error(path: &Path, e: &std::io::Error) -> Failure {
    // 5 access denied, 32 sharing violation: the exe is in use.
    if matches!(e.raw_os_error(), Some(5 | 32)) && path.extension().is_some_and(|x| x == "exe") {
        return Failure::Running;
    }
    Failure::Files(format!("{}: {e}", path.display()))
}

fn reg(r: std::io::Result<()>) -> Result<(), Failure> {
    r.map_err(|e| Failure::Registry(e.to_string()))
}

/// Installs with `c`, calling `progress(step)` before each step; what it
/// could not do on the way, if anything.
pub fn install(paths: &Paths, c: &Choices, mut progress: impl FnMut(usize)) -> Result<Vec<Note>, Failure> {
    if running(paths) {
        return Err(Failure::Running);
    }
    let mut notes = Vec::new();
    progress(0);
    let exe_bytes = taser_exe().ok_or(Failure::Damaged)?;
    let exe = paths.exe();
    write_file(&exe, &exe_bytes)?;
    let uninstaller = paths.uninstaller();
    let me = std::env::current_exe().map_err(|e| Failure::Files(e.to_string()))?;
    if !same_file(&me, &uninstaller) {
        let bytes = std::fs::read(&me).map_err(|e| file_error(&me, &e))?;
        write_file(&uninstaller, &bytes)?;
    }
    // The "Installed apps" entry right after the files: whatever fails from
    // here on, what is on disk can be removed from there.
    let size = [&exe, &uninstaller].iter().filter_map(|p| p.metadata().ok()).map(|m| m.len()).sum::<u64>();
    register_uninstall(paths, (size / 1024).try_into().unwrap_or(u32::MAX))?;
    let [license, notices] = paths.licences();
    write_file(&license, LICENSE.as_bytes())?;
    write_file(&notices, &notices_text().ok_or(Failure::Damaged)?)?;

    progress(1);
    if let Some(path) = paths.settings() {
        match save_settings(&path, c) {
            Ok(None) => {}
            Ok(Some(why)) => {
                eprintln!("taser-setup: settings.json left as it is ({why})");
                notes.extend(unsaved(c, Note::SettingsKept(why)));
            }
            Err(e) => {
                eprintln!("taser-setup: settings.json not saved: {e}");
                notes.extend(unsaved(c, Note::SettingsFailed(format!("{}: {e}", path.display()))));
            }
        }
    }

    progress(2);
    let _com = system::Com::init();
    for (want, link) in [(c.desktop, &paths.desktop_link), (c.start_menu, &paths.start_menu_link)] {
        let Some(link) = link else { continue };
        let done = if want { system::create_shortcut(link, &exe, i18n::t("shortcut.tip")) } else { remove_file(link) };
        if let Err(e) = done {
            eprintln!("taser-setup: shortcut {}: {e}", link.display());
            notes.push(Note::Shortcut(format!("{}: {e}", link.display())));
        }
    }

    progress(3);
    if c.register {
        register_browser(&exe)?;
    } else {
        unregister_browser()?;
    }
    #[cfg(not(feature = "selftest"))]
    system::notify_associations_changed();
    Ok(notes)
}

/// Writes `c` into the settings.json at `path`; the reason when the file is
/// left as it is (`choices::Merge::Keep`).
fn save_settings(path: &Path, c: &Choices) -> std::io::Result<Option<&'static str>> {
    let existing = match std::fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    match choices::merge(existing.as_deref(), c) {
        Merge::Write(bytes) => store::write_atomic(path, &bytes, existing.is_some()).map(|()| None).inspect_err(|_| {
            let _ = remove_file(&store::sibling(path, ".tmp"));
        }),
        Merge::Keep(why) => Ok(Some(why)),
    }
}

/// `store::write_atomic` without a backup; its `.tmp` (tens of MB for an
/// exe) does not stay behind when the write or the rename fails.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    store::write_atomic(path, bytes, false).map_err(|e| {
        let _ = remove_file(&store::sibling(path, ".tmp"));
        file_error(path, &e)
    })
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Removes a file; a missing one is fine.
pub fn remove_file(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// `"path"`: a command line's program, quoted.
fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

/// The entry in Settings → Installed apps (and the old Programs and
/// Features).
fn register_uninstall(paths: &Paths, size_kib: u32) -> Result<(), Failure> {
    let key = uninstall_key();
    let exe = paths.exe();
    let uninstaller = quoted(&paths.uninstaller());
    let icon = format!("{},0", exe.display());
    let dir = paths.dir.display().to_string();
    for (name, value) in [
        ("DisplayName", Value::Str("Taser")),
        ("DisplayVersion", Value::Str(VERSION)),
        ("Publisher", Value::Str("Taser")),
        ("DisplayIcon", Value::Str(&icon)),
        ("InstallLocation", Value::Str(&dir)),
        ("UninstallString", Value::Str(&format!("{uninstaller} --uninstall"))),
        ("QuietUninstallString", Value::Str(&format!("{uninstaller} --uninstall --quiet"))),
        ("NoModify", Value::Dword(1)),
        ("NoRepair", Value::Dword(1)),
        ("EstimatedSize", Value::Dword(size_kib)),
    ] {
        reg(system::reg_set(&key, Some(name), value))?;
    }
    Ok(())
}

/// Lists Taser as a browser for http and https ("Registering a browser" in
/// Microsoft's docs): its client key with capabilities, the ProgID links
/// open with, and its line in `RegisteredApplications`. Making it the
/// default is the user's own choice in Settings; Windows allows no other way.
fn register_browser(exe: &Path) -> Result<(), Failure> {
    let client = client_key();
    let prog_id = prog_id_key();
    let icon = format!("{},0", exe.display());
    let open = quoted(exe);
    let open_url = format!("{open} \"%1\"");
    let caps = format!(r"{client}\Capabilities");
    let writes: [(String, Option<&str>, Value); 14] = [
        (client.clone(), None, Value::Str("Taser")),
        (format!(r"{client}\DefaultIcon"), None, Value::Str(&icon)),
        (format!(r"{client}\shell\open\command"), None, Value::Str(&open)),
        (caps.clone(), Some("ApplicationName"), Value::Str("Taser")),
        (caps.clone(), Some("ApplicationDescription"), Value::Str(i18n::t("registry.description"))),
        (caps.clone(), Some("ApplicationIcon"), Value::Str(&icon)),
        (format!(r"{caps}\StartMenu"), Some("StartMenuInternet"), Value::Str("Taser")),
        (format!(r"{caps}\URLAssociations"), Some("http"), Value::Str("TaserURL")),
        (format!(r"{caps}\URLAssociations"), Some("https"), Value::Str("TaserURL")),
        (prog_id.clone(), None, Value::Str(i18n::t("registry.url-handler"))),
        (format!(r"{prog_id}\DefaultIcon"), None, Value::Str(&icon)),
        (format!(r"{prog_id}\shell\open\command"), None, Value::Str(&open_url)),
        (format!(r"{prog_id}\Application"), Some("ApplicationName"), Value::Str("Taser")),
        (format!(r"{prog_id}\Application"), Some("ApplicationIcon"), Value::Str(&icon)),
    ];
    for (key, name, value) in writes {
        reg(system::reg_set(&key, name, value))?;
    }
    // The path is relative to the hive (HKCU) the value is in.
    reg(system::reg_set(&registered_apps_key(), Some(REGISTERED_NAME), Value::Str(&caps)))
}

fn unregister_browser() -> Result<(), Failure> {
    reg(system::reg_delete_value(&registered_apps_key(), REGISTERED_NAME))?;
    reg(system::reg_delete_tree(&client_key()))?;
    reg(system::reg_delete_tree(&prog_id_key()))
}

/// What `uninstall` did.
#[derive(Debug, Default)]
pub struct Removal {
    /// What could not be removed (shown to the user, if any).
    pub left: Vec<String>,
    /// The "Installed apps" entry is gone, so nothing points at
    /// uninstall.exe any more and it may delete itself.
    pub entry_gone: bool,
}

/// Removes Taser from `paths`.
pub fn uninstall(paths: &Paths, delete_data: bool) -> Removal {
    let mut left = Vec::new();
    let mut entry_gone = false;
    let note = |left: &mut Vec<String>, what: &Path, e: std::io::Error| left.push(format!("{}: {e}", what.display()));
    for link in [&paths.desktop_link, &paths.start_menu_link].into_iter().flatten() {
        if let Err(e) = remove_file(link) {
            note(&mut left, link, e);
        }
    }
    if let Err(Failure::Registry(e)) = unregister_browser() {
        left.push(i18n::tf("removal.left-registry", &[("reason", &e)]));
    }
    #[cfg(not(feature = "selftest"))]
    system::notify_associations_changed();
    let exe = paths.exe();
    // "Open Taser when Windows starts", if the user turned it on.
    if let Err(e) = autostart::remove(&autostart::Keys::under(REG_BASE), &exe) {
        left.push(i18n::tf("removal.left-registry", &[("reason", &e.to_string())]));
    }
    let exe_gone = match remove_file(&exe) {
        Ok(()) => true,
        Err(e) => {
            note(&mut left, &exe, e);
            false
        }
    };
    for leftover in [store::sibling(&exe, ".tmp"), store::sibling(&paths.uninstaller(), ".tmp")] {
        let _ = remove_file(&leftover);
    }
    for file in paths.licences() {
        let _ = remove_file(&store::sibling(&file, ".tmp"));
        if let Err(e) = remove_file(&file) {
            note(&mut left, &file, e);
        }
    }
    // The "Installed apps" entry goes last, and only with taser.exe: while
    // it stays, removing can be tried again from there.
    if exe_gone {
        match system::reg_delete_tree(&uninstall_key()) {
            Ok(()) => entry_gone = true,
            Err(e) => left.push(i18n::tf("removal.left-registry", &[("reason", &e.to_string())])),
        }
        #[cfg(feature = "selftest")]
        if let Err(e) = system::reg_delete_tree(system::SELFTEST_ROOT) {
            left.push(i18n::tf("removal.left-registry", &[("reason", &e.to_string())]));
        }
    }
    if let Some(profile) = paths.profile.as_deref() {
        remove_data(profile, delete_data, &mut left);
    }
    Removal { left, entry_gone }
}

/// The data folder `profile`: all of it with `delete_data`. A kept one still
/// loses the copy of another browser's history that a cut-short import leaves.
fn remove_data(profile: &Path, delete_data: bool, left: &mut Vec<String>) {
    if !is_profile_folder(profile) {
        if delete_data {
            left.push(i18n::tf("removal.left-not-profile", &[("path", &profile.display().to_string())]));
        }
        return;
    }
    let copy = profile.join(browsers::IMPORT_COPY);
    let (what, removed) =
        if delete_data { (profile, remove_dir_retrying(profile)) } else { (copy.as_path(), remove_copy(&copy)) };
    if let Err(e) = removed {
        left.push(format!("{}: {e}", what.display()));
    }
}

/// Removes the history copy's folder. A link or junction in its place goes
/// itself, never what it points at.
fn remove_copy(copy: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(copy) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(meta) if meta.file_type().is_symlink() => std::fs::remove_dir(copy).or_else(|_| remove_file(copy)),
        Ok(meta) if meta.is_dir() => remove_dir_retrying(copy),
        Ok(_) => remove_file(copy),
    }
}

/// Removes a folder and everything in it; a missing one is fine. Retries
/// for about 3 s: WebView2 processes can hold files for a moment after
/// Taser (or the wizard) has closed.
pub fn remove_dir_retrying(dir: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            r => return r,
        }
    }
}

/// Only a folder named as Taser names its profile is ever deleted whole.
fn is_profile_folder(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let names: &[&str] = if cfg!(feature = "selftest") { &["profile"] } else { &["Taser", "X-Browser"] };
    path.is_absolute() && names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_no_to_ublock_gets_its_own_note() {
        let no = Choices { ublock: false, ..Choices::default() };
        let kept = Note::SettingsKept("newer");
        assert_eq!(unsaved(&no, kept.clone()).collect::<Vec<_>>(), [kept.clone(), Note::UblockKept]);
        let failed = Note::SettingsFailed("C:\\x: denied".into());
        assert_eq!(unsaved(&no, failed.clone()).collect::<Vec<_>>(), [failed, Note::UblockKept]);
        assert_eq!(
            unsaved(&Choices::default(), kept.clone()).collect::<Vec<_>>(),
            std::slice::from_ref(&kept),
            "ticked: nothing was lost"
        );
        assert_eq!(serde_json::to_value(Note::UblockKept).unwrap(), serde_json::json!({"code": "ublock-kept"}));
        let mut import = Choices::default();
        import.set_import(Some(crate::browsers::Browser::Chrome));
        assert_eq!(unsaved(&import, kept.clone()).collect::<Vec<_>>(), [kept, Note::ImportKept]);
        assert_eq!(serde_json::to_value(Note::ImportKept).unwrap(), serde_json::json!({"code": "import-kept"}));
    }

    #[test]
    fn a_kept_data_folder_still_loses_the_history_copy() {
        let case = std::env::temp_dir().join(format!("taser-setup-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&case);
        let profile = case.join(if cfg!(feature = "selftest") { "profile" } else { "Taser" });
        let copy = profile.join(browsers::IMPORT_COPY);
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::write(copy.join("History"), b"x").unwrap();
        std::fs::write(profile.join("history.jsonl"), b"x").unwrap();
        let mut left = Vec::new();
        remove_data(&profile, false, &mut left);
        assert!(left.is_empty(), "{left:?}");
        assert!(!copy.exists() && profile.join("history.jsonl").exists());

        // A junction in its place: the folder it points at stays whole.
        let elsewhere = case.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("kept"), b"x").unwrap();
        let made =
            std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&copy).arg(&elsewhere).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        remove_data(&profile, false, &mut left);
        assert!(left.is_empty(), "{left:?}");
        assert!(std::fs::symlink_metadata(&copy).is_err() && elsewhere.join("kept").exists());
        std::fs::remove_dir_all(&case).unwrap();
    }

    #[test]
    fn payload_is_tasers_exe_or_nothing() {
        // Built without taser.exe next to it, the payload is empty and
        // setup refuses to install instead of writing junk.
        match taser_exe() {
            Some(exe) => assert!(exe.len() > 100_000, "{} bytes", exe.len()),
            None => assert!(PAYLOAD.is_empty(), "a payload that does not inflate"),
        }
    }

    #[test]
    fn licences_are_carried_whole() {
        let notices = String::from_utf8(notices_text().expect("notices inflate")).unwrap();
        assert!(notices.starts_with("Third-party software in Taser"), "{}", &notices[..60]);
        for name in ["wry", "tao", "webview2-com-sys", "serde_json", "miniz_oxide"] {
            assert!(notices.contains(&format!("\n{name} ")), "{name} missing");
        }
        assert!(notices.contains("Copyright (C) Microsoft Corporation"), "WebView2 SDK licence missing");
        assert!(LICENSE.starts_with("MIT License"));
    }

    #[test]
    fn keys_sit_under_the_users_software_key() {
        for key in [uninstall_key(), client_key(), prog_id_key(), registered_apps_key()] {
            assert!(key.starts_with(REG_BASE), "{key}");
        }
        assert!(uninstall_key().ends_with(r"\Microsoft\Windows\CurrentVersion\Uninstall\Taser"));
        assert!(client_key().ends_with(r"\Clients\StartMenuInternet\Taser"));
    }

    #[test]
    fn only_a_profile_folder_is_deleted_whole() {
        if cfg!(feature = "selftest") {
            assert!(is_profile_folder(Path::new(r"C:\t\profile")));
        } else {
            assert!(is_profile_folder(Path::new(r"C:\Users\x\AppData\Local\Taser")));
            assert!(is_profile_folder(Path::new(r"C:\Users\x\AppData\Local\X-Browser")));
        }
        assert!(!is_profile_folder(Path::new(r"C:\Users\x\AppData\Local")));
        assert!(!is_profile_folder(Path::new(r"C:\")));
        assert!(!is_profile_folder(Path::new("Taser")));
    }

    #[test]
    fn damaged_payloads_are_refused() {
        let good = miniz_oxide::deflate::compress_to_vec_zlib(b"MZ and more", 6);
        assert_eq!(
            miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&good, 100).ok(),
            Some(b"MZ and more".to_vec())
        );
        let mut bad = good.clone();
        let last = bad.len() - 1;
        bad[last] ^= 1; // the Adler-32
        assert!(miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&bad, 100).is_err());
        assert!(miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&good[..good.len() - 3], 100).is_err());
    }
}
