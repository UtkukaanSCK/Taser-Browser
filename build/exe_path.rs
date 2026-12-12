//! Where Setup's build script looks for the `taser.exe` of the same build,
//! shared with Setup's unit tests (installer/src/main.rs includes this file
//! under `cfg(test)`), the way `res.rs` is.

use std::ffi::OsStr;
use std::path::Path;

/// The profile folder (`target/[<triple>/]<profile>`) a build script's
/// `OUT_DIR` is under: the parent of the nearest ancestor named `build`.
///
/// `OUT_DIR` is `<profile>/build/<pkg>-<hash>/out` with older cargo and
/// `<profile>/build/<pkg>/<hash>/out` with the cargo that
/// `rust-toolchain.toml` pins, so counting folders up from it is not
/// stable. `None` when no ancestor is named `build` or it has no parent folder.
pub fn profile_dir(out_dir: &Path) -> Option<&Path> {
    let build = out_dir.ancestors().find(|dir| dir.file_name() == Some(OsStr::new("build")))?;
    build.parent().filter(|profile| !profile.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(out: &str) -> Option<&Path> {
        profile_dir(Path::new(out))
    }

    #[test]
    fn hash_in_the_package_folder() {
        assert_eq!(dir("target/release/build/taser-setup-0123abcd/out"), Some(Path::new("target/release")));
    }

    #[test]
    fn hash_folder_below_the_package() {
        assert_eq!(dir("target/release/build/taser-setup/0123abcd/out"), Some(Path::new("target/release")));
    }

    #[test]
    fn with_a_target_triple() {
        let triple = Path::new("target/aarch64-pc-windows-msvc/release");
        assert_eq!(dir("target/aarch64-pc-windows-msvc/release/build/taser-setup-0123abcd/out"), Some(triple));
        assert_eq!(dir("target/aarch64-pc-windows-msvc/release/build/taser-setup/0123abcd/out"), Some(triple));
    }

    #[test]
    fn absolute_windows_path() {
        let out = r"C:\work\target\x86_64-pc-windows-msvc\release\build\taser-setup\0123abcd\out";
        let want = r"C:\work\target\x86_64-pc-windows-msvc\release";
        if cfg!(windows) {
            assert_eq!(dir(out), Some(Path::new(want)));
        }
    }

    #[test]
    fn a_build_folder_above_the_target_folder_is_not_taken() {
        assert_eq!(
            dir("/src/build/target/debug/build/taser-setup/0123abcd/out"),
            Some(Path::new("/src/build/target/debug"))
        );
    }

    #[test]
    fn no_build_folder() {
        assert_eq!(dir("target/release/taser-setup/out"), None);
        assert_eq!(dir("out"), None);
        assert_eq!(dir(""), None);
    }

    #[test]
    fn a_build_folder_at_the_root_has_no_profile_folder() {
        assert_eq!(dir("/"), None);
        assert_eq!(dir("build"), None);
    }
}
