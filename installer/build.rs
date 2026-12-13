//! Builds what taser-setup.exe carries:
//!
//! - `taser.z`: the taser.exe of the same build profile, zlib-compressed.
//!   It is looked up next to this build's own output
//!   (`target/[<triple>/]<profile>/taser.exe`) or taken from `$TASER_EXE`.
//!   Build taser first: `cargo build --release`, then
//!   `cargo build --release -p taser-setup`. Without it the payload is empty
//!   (a release build says so as a warning) and setup refuses to install.
//! - `notices.z`: THIRD-PARTY-NOTICES.txt (build/make_notices.py),
//!   zlib-compressed; setup writes it next to taser.exe.
//! - `logo.png`: the largest (PNG) image of assets/taser.ico, for the pages.
//! - `setup.res`: the icon, the version (Properties > Details) and a
//!   manifest (`asInvoker`: an exe named "setup" would otherwise be
//!   elevated by Windows' installer detection; per-monitor DPI; common
//!   controls 6 for the message boxes).
//! - `TASER_VERSION`: the version in the root Cargo.toml.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[path = "../build/exe_path.rs"]
mod exe_path;
#[path = "../build/res.rs"]
mod res;

const ICON: &str = "../assets/taser.ico";
const ROOT_MANIFEST: &str = "../Cargo.toml";
const LICENSE: &str = "../LICENSE";
const NOTICES: &str = "../THIRD-PARTY-NOTICES.txt";

const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="Taser.Setup" version="1.0.0.0"/>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
</assembly>
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../build/exe_path.rs");
    println!("cargo:rerun-if-changed=../build/res.rs");
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-changed={ROOT_MANIFEST}");
    println!("cargo:rerun-if-changed={LICENSE}");
    println!("cargo:rerun-if-changed={NOTICES}");
    println!("cargo:rerun-if-env-changed=TASER_EXE");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let version = root_version().unwrap_or_else(|| panic!("{ROOT_MANIFEST}: no package version"));
    println!("cargo:rustc-env=TASER_VERSION={version}");

    let ico = fs::read(ICON).unwrap_or_else(|e| panic!("{ICON}: {e}"));
    let logo = largest_png(&ico).unwrap_or_else(|| panic!("{ICON}: no PNG image"));
    write(&out.join("logo.png"), logo);

    write(&out.join("taser.z"), &payload(&out));
    let notices = fs::read(NOTICES).unwrap_or_else(|e| panic!("{NOTICES}: {e}"));
    write(&out.join("notices.z"), &miniz_oxide::deflate::compress_to_vec_zlib(&notices, 9));

    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os == "windows" && target_env == "msvc" {
        res::require_static_crt();
        let license = fs::read_to_string(LICENSE).unwrap_or_else(|e| panic!("{LICENSE}: {e}"));
        // The name the release ships this architecture's Setup under
        // (.github/workflows/release.yml), as Explorer shows it.
        let file_name = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "taser-setup-arm64.exe",
            _ => "taser-setup.exe",
        };
        let info = res::Version {
            description: "Taser Setup",
            file_name,
            version: &version,
            copyright: res::copyright_line(&license).unwrap_or_else(|| panic!("{LICENSE}: no copyright line")),
        };
        let res = res::to_res(&ico, Some(MANIFEST), &info).unwrap_or_else(|e| panic!("{ICON}: {e}"));
        let path = out.join("setup.res");
        write(&path, &res);
        println!("cargo:rustc-link-arg-bins={}", path.display());
        // Setup runs from the Downloads folder, where any page can drop a
        // file. The DLLs it imports that are not KnownDLLs (dwmapi, comctl32,
        // ...) would be looked up there first: have the loader take
        // them from System32 only (LOAD_LIBRARY_SEARCH_SYSTEM32).
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}

fn write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

/// `version = "..."` in the root package's `[package]` table.
fn root_version() -> Option<String> {
    let text = fs::read_to_string(ROOT_MANIFEST).ok()?;
    let package = text.split("\n[").find(|t| t.starts_with("[package]") || t.starts_with("package]"))?;
    package.lines().find_map(|line| {
        let value = line.strip_prefix("version")?.trim_start().strip_prefix('=')?.trim();
        Some(value.strip_prefix('"')?.strip_suffix('"')?.to_owned())
    })
}

/// The largest PNG-coded image in an .ico file.
fn largest_png(ico: &[u8]) -> Option<&[u8]> {
    let count = u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?);
    (0..usize::from(count))
        .filter_map(|i| {
            let dir = ico.get(6 + 16 * i..22 + 16 * i)?;
            let size = u32::from_le_bytes(dir[8..12].try_into().ok()?) as usize;
            let offset = u32::from_le_bytes(dir[12..16].try_into().ok()?) as usize;
            ico.get(offset..offset.checked_add(size)?)
        })
        .filter(|image| image.starts_with(b"\x89PNG\r\n\x1a\n"))
        .max_by_key(|image| image.len())
}

/// taser.exe, compressed; empty when it is not there. A `$TASER_EXE` that
/// cannot be read stops the build (the release workflow sets it, so a
/// setup without Taser inside is never published); a relative one is taken
/// from the workspace root, where cargo is run, not from `installer/`.
fn payload(out: &Path) -> Vec<u8> {
    if let Some(exe) = env::var_os("TASER_EXE").map(PathBuf::from) {
        let exe = if exe.is_absolute() { exe } else { Path::new("..").join(exe) };
        println!("cargo:rerun-if-changed={}", exe.display());
        let bytes = fs::read(&exe).unwrap_or_else(|e| panic!("TASER_EXE {}: {e}", exe.display()));
        return miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 9);
    }
    // OUT_DIR is under target/[<triple>/]<profile>/build/, one folder deeper
    // with some cargo versions (<pkg>/<hash>/out, not <pkg>-<hash>/out): find
    // the profile folder by the name `build`, not by counting folders.
    let release = env::var("PROFILE").as_deref() == Ok("release");
    let Some(exe) = exe_path::profile_dir(out).map(|d| d.join("taser.exe")) else {
        if release {
            println!(
                "cargo:warning=no taser.exe to carry (OUT_DIR {} is not under a build folder); set TASER_EXE",
                out.display()
            );
        }
        return Vec::new();
    };
    println!("cargo:rerun-if-changed={}", exe.display());
    match fs::read(&exe) {
        Ok(bytes) => miniz_oxide::deflate::compress_to_vec_zlib(&bytes, 9),
        Err(e) => {
            if release {
                println!("cargo:warning=no taser.exe to carry ({}: {e}); build taser first", exe.display());
            }
            Vec::new()
        }
    }
}
