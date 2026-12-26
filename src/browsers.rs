//! The browsers whose data can be brought over, and where their profiles
//! are. Shared by Setup, which only looks whether one is there, and Taser
//! (`import`), which reads it. All three keep a Chromium profile.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A closed set: the id is what settings.json and the Setup page carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Browser {
    Chrome,
    Edge,
    Brave,
}

impl Browser {
    pub const ALL: [Browser; 3] = [Browser::Chrome, Browser::Edge, Browser::Brave];

    pub fn id(self) -> &'static str {
        match self {
            Browser::Chrome => "chrome",
            Browser::Edge => "edge",
            Browser::Brave => "brave",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.id() == id)
    }

    /// The product's name, the same in every language.
    pub fn name(self) -> &'static str {
        match self {
            Browser::Chrome => "Google Chrome",
            Browser::Edge => "Microsoft Edge",
            Browser::Brave => "Brave",
        }
    }

    /// Its "User Data" folder under `%LOCALAPPDATA%`.
    pub fn user_data(self, local_app_data: &Path) -> PathBuf {
        let parts: [&str; 2] = match self {
            Browser::Chrome => ["Google", "Chrome"],
            Browser::Edge => ["Microsoft", "Edge"],
            Browser::Brave => ["BraveSoftware", "Brave-Browser"],
        };
        local_app_data.join(parts[0]).join(parts[1]).join("User Data")
    }
}

/// The folder in Taser's data folder that another browser's history is copied
/// to while it is read (`import`). It holds history while it exists, so the
/// uninstaller removes it even when the data is kept.
pub const IMPORT_COPY: &str = "import-tmp";

/// Where the browsers keep their data: `%LOCALAPPDATA%`. A self-test build
/// looks under its own folder instead, and never at the real browsers.
pub fn local_app_data() -> Option<PathBuf> {
    #[cfg(feature = "selftest")]
    {
        Some(crate::store::selftest_dir().join("Browsers"))
    }
    #[cfg(not(feature = "selftest"))]
    {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())
    }
}

/// The browsers that have been run at least once (their `Local State` file
/// is there). Nothing in them is opened.
pub fn found(local_app_data: &Path) -> Vec<Browser> {
    Browser::ALL.into_iter().filter(|b| b.user_data(local_app_data).join("Local State").is_file()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_a_closed_set() {
        for b in Browser::ALL {
            assert_eq!(Browser::from_id(b.id()), Some(b));
            assert_eq!(serde_json::to_value(b).unwrap(), b.id());
        }
        for junk in ["", "Chrome", "firefox", "chrome ", "..", "none"] {
            assert_eq!(Browser::from_id(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn only_a_browser_with_its_local_state_is_found() {
        let dir = std::env::temp_dir().join(format!("taser-browsers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found(&dir), [], "nothing there at all");
        std::fs::create_dir_all(Browser::Edge.user_data(&dir)).unwrap();
        std::fs::create_dir_all(Browser::Brave.user_data(&dir).join("Local State")).unwrap();
        assert_eq!(found(&dir), [], "a folder alone, or a folder named like the file");
        std::fs::write(Browser::Edge.user_data(&dir).join("Local State"), "{}").unwrap();
        assert_eq!(found(&dir), [Browser::Edge]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
