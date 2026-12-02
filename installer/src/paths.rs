//! Where setup puts things. A normal build uses the real places for the
//! current user; a `selftest` build moves every one of them under
//! `$XB_SELFTEST_DIR` (and the registry under `HKCU\Software\TaserSelftest`,
//! see `system`), so a test install never touches the real ones.

use crate::store;
use std::path::{Path, PathBuf};

/// The browser's file name in the install folder.
pub const EXE: &str = "taser.exe";
/// This program's copy in the install folder, run by "Installed apps".
pub const UNINSTALLER: &str = "uninstall.exe";
/// Taser's licence and the third-party notices, next to taser.exe.
pub const LICENSE: &str = "LICENSE.txt";
pub const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
/// The shortcuts' file name (desktop and Start menu).
pub const LINK: &str = "Taser.lnk";

#[derive(Debug, Clone)]
pub struct Paths {
    /// The install folder: `%LOCALAPPDATA%\Programs\Taser`.
    pub dir: PathBuf,
    /// Taser's profile folder (`store::data_dir`, the same one taser.exe
    /// picks), where settings.json goes. None without `%LOCALAPPDATA%`.
    pub profile: Option<PathBuf>,
    pub desktop_link: Option<PathBuf>,
    pub start_menu_link: Option<PathBuf>,
}

impl Paths {
    pub fn exe(&self) -> PathBuf {
        self.dir.join(EXE)
    }

    pub fn uninstaller(&self) -> PathBuf {
        self.dir.join(UNINSTALLER)
    }

    /// LICENSE.txt and THIRD-PARTY-NOTICES.txt in the install folder.
    pub fn licences(&self) -> [PathBuf; 2] {
        [self.dir.join(LICENSE), self.dir.join(NOTICES)]
    }

    pub fn settings(&self) -> Option<PathBuf> {
        self.profile.as_ref().map(|p| p.join("settings.json"))
    }

    /// The current user's places.
    #[cfg(not(feature = "selftest"))]
    pub fn current() -> Option<Self> {
        use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs};
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
        Some(Self {
            dir: local.join("Programs").join("Taser"),
            profile: store::data_dir(),
            desktop_link: crate::system::known_folder(&FOLDERID_Desktop).map(|d| d.join(LINK)),
            start_menu_link: crate::system::known_folder(&FOLDERID_Programs).map(|d| d.join(LINK)),
        })
    }

    /// Everything under the self-test folder.
    #[cfg(feature = "selftest")]
    pub fn current() -> Option<Self> {
        let base = store::selftest_dir();
        Some(Self {
            dir: base.join("install").join("Taser"),
            profile: store::data_dir(),
            desktop_link: Some(base.join("shortcuts").join("Desktop").join(LINK)),
            start_menu_link: Some(base.join("shortcuts").join("Programs").join(LINK)),
        })
    }
}

/// FNV-1a of the lowercased profile path, as 16 hex digits: the same as
/// taser's `instance::profile_hash`, which names its single-instance mutex
/// `Local\X-Browser-<hash>` (`system::taser_running`). Both test the same
/// fixed value, so a change on one side fails a test.
pub fn profile_hash(dir: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in dir.to_string_lossy().to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_hash_matches_taser() {
        // The same value is asserted in taser's src/instance.rs.
        assert_eq!(profile_hash(Path::new(r"C:\Users\x\AppData\Local\Taser")), "98e7bedf8f90370b");
        assert_eq!(profile_hash(Path::new(r"c:\users\X\appdata\local\taser")), "98e7bedf8f90370b");
    }

    #[test]
    fn files_sit_in_the_install_folder() {
        let p = Paths {
            dir: PathBuf::from(r"C:\Users\x\AppData\Local\Programs\Taser"),
            profile: Some(PathBuf::from(r"C:\Users\x\AppData\Local\Taser")),
            desktop_link: None,
            start_menu_link: None,
        };
        assert_eq!(p.exe(), PathBuf::from(r"C:\Users\x\AppData\Local\Programs\Taser\taser.exe"));
        assert_eq!(p.uninstaller(), PathBuf::from(r"C:\Users\x\AppData\Local\Programs\Taser\uninstall.exe"));
        assert_eq!(p.settings(), Some(PathBuf::from(r"C:\Users\x\AppData\Local\Taser\settings.json")));
    }
}
