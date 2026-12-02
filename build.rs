//! Embeds assets/taser.ico in the exe as icon resource 1, with no
//! build dependencies: the .ico is rewritten as a compiled resource file
//! (.res) and handed straight to link.exe, which accepts .res inputs. That
//! gives Explorer its file icon, and main.rs loads the same resource for the
//! window and the taskbar. Regenerate the .ico with assets/make_icon.py.

use std::env;
use std::fs;
use std::path::PathBuf;

#[path = "build/res.rs"]
mod res;

const ICON: &str = "assets/taser.ico";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/res.rs");
    println!("cargo:rerun-if-changed={ICON}");
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if os != "windows" || target_env != "msvc" {
        return;
    }
    let ico = fs::read(ICON).unwrap_or_else(|e| panic!("{ICON}: {e}"));
    let res = res::to_res(&ico, None).unwrap_or_else(|e| panic!("{ICON}: {e}"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("taser.res");
    fs::write(&out, res).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
