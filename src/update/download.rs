//! Downloading a newer Taser's Setup and checking it before it runs.
//!
//! - Both addresses are built from a checked `Version` and the checked
//!   `Repo` the release's by-number answer named (`Repo::file_url`):
//!   `https://github.com/<owner>/<repo>/releases/download/v<version>/SHA256SUMS.txt`
//!   and `…/<Setup>`, where `<Setup>` is the release's Setup for the
//!   architecture this Taser was built for (`SETUP`): `taser-setup.exe` for
//!   x64, `taser-setup-arm64.exe` for ARM64. The requests may reach
//!   `DOWNLOAD_HOSTS` only, on port 443, redirects included (GitHub sends
//!   the files from its asset hosts).
//! - `SHA256SUMS.txt` (at most 4 KiB; missing or larger is `Sums`) must name
//!   that Setup on exactly one line. Setup (at most `MAX_SETUP`, at
//!   least `MIN_SETUP`; `.github/workflows/release.yml` refuses to publish
//!   one outside them) is hashed in memory; on a mismatch nothing is written.
//! - The bytes go to a new file in `<profile>\update\` (a folder that is a
//!   link or junction is refused, and emptied first), written with read-only
//!   sharing, synced and closed. The file is then opened again for reading
//!   with read-only sharing and read back through that handle, compared with
//!   the checked bytes. Between that close and that open another program of
//!   the same user could open it, or put a link in its place; the open does
//!   not follow links (a reparse point is refused) and the read-back catches
//!   a change. `Verified` keeps the handle, so until Setup has started no
//!   other program can write, rename or delete the file at that name. The
//!   folders above it are not pinned: a program running as the same user
//!   could still move them.
//! - Every failure has a short code (`Failure::code`) and is logged by that
//!   code and the error's kind or number; never with an address or a path.
//! - `clean` empties the folder at each start. No Mark-of-the-Web is
//!   written: the file was checked here, not just downloaded.
//!
//! The SHA-256 sums come from the same release as Setup: they catch a
//! download that is broken or not the one in the release, not who made the
//! release.

use super::{Repo, Version};
use crate::net::{Limits, NetError};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The only hosts the downloads may reach, on port 443, redirects included.
pub const DOWNLOAD_HOSTS: &[&str] =
    &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
/// The release's x64 Setup, as the release and `SHA256SUMS.txt` name it.
/// Every released Taser looks for this name, so it never changes.
const SETUP_X64: &str = "taser-setup.exe";
/// The release's ARM64 Setup. Released Tasers before ARM64 builds skip its
/// line in `SHA256SUMS.txt` (`parse_sums` compares names exactly).
const SETUP_ARM64: &str = "taser-setup-arm64.exe";

/// An architecture a release has a Setup for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arch {
    X64,
    Arm64,
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("the update check knows a release Setup for x86_64 and aarch64 only");

impl Arch {
    /// The architecture this Taser was built for. An x64 Taser run under
    /// emulation on an ARM64 PC is still x64 here, so it keeps updating to
    /// the x64 Setup, which installs the build it runs as.
    const BUILT: Self = if cfg!(target_arch = "aarch64") { Self::Arm64 } else { Self::X64 };

    /// The name of the release's Setup for this architecture.
    const fn setup(self) -> &'static str {
        match self {
            Self::X64 => SETUP_X64,
            Self::Arm64 => SETUP_ARM64,
        }
    }
}

/// The release's Setup this build downloads: the one of its own
/// architecture (`Arch::BUILT`), fixed when it is compiled.
pub(super) const SETUP: &str = Arch::BUILT.setup();
const SUMS: &str = "SHA256SUMS.txt";
/// The release files the check reads the addresses of (`read_release`).
pub(super) const FILES: [&str; 2] = [SETUP, SUMS];
/// The folder in the profile the download is kept in until it runs.
pub const FOLDER: &str = "update";
/// Largest sums file read.
const MAX_SUMS: usize = 4 * 1024;
/// Largest Setup read. Kept equal to the release workflow's upper bound
/// (`.github/workflows/release.yml`, "Check the Setup size"): a release
/// over it could never be installed from an older Taser.
const MAX_SETUP: usize = 32 << 20;
/// Smaller than this is not a Setup that carries Taser: refused as `Hash`,
/// whatever the sums say. Kept equal to the workflow's lower bound too.
const MIN_SETUP: usize = 256 * 1024;
/// Read-back chunk.
const CHUNK: usize = 64 * 1024;
const SUMS_DEADLINE: Duration = Duration::from_secs(60);
const SETUP_DEADLINE: Duration = Duration::from_secs(10 * 60);
/// `FILE_ATTRIBUTE_DIRECTORY` and `FILE_ATTRIBUTE_REPARSE_POINT`.
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_REPARSE: u32 = 0x400;

/// Why a download did not end in a checked Setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// A request failed or did not answer 200 (a missing file included).
    Network,
    /// `SHA256SUMS.txt` does not name Setup on exactly one good line.
    Sums,
    /// Setup is not what the sums name (or too small to be Setup).
    Hash,
    /// The update folder could not be used, or the file written or read.
    Disk,
    /// Windows did not start Setup.
    Start,
    /// Windows refused to start Setup by policy or antivirus (Smart App
    /// Control, WDAC, a virus warning).
    Blocked,
    Cancelled,
}

impl Failure {
    /// The code the update page words (never shown as is to a page).
    pub fn code(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Sums => "sums",
            Self::Hash => "hash",
            Self::Disk => "disk",
            Self::Start => "start",
            Self::Blocked => "blocked",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A file of the release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asset {
    Sums,
    Setup,
}

impl Asset {
    fn name(self) -> &'static str {
        match self {
            Self::Sums => SUMS,
            Self::Setup => SETUP,
        }
    }

    fn max_body(self) -> usize {
        match self {
            Self::Sums => MAX_SUMS,
            Self::Setup => MAX_SETUP,
        }
    }

    fn deadline(self) -> Duration {
        match self {
            Self::Sums => SUMS_DEADLINE,
            Self::Setup => SETUP_DEADLINE,
        }
    }

    /// What it means when the release has no such file, or a larger one.
    fn missing(self) -> Failure {
        match self {
            Self::Sums => Failure::Sums,
            Self::Setup => Failure::Network,
        }
    }
}

/// A checked Setup on disk, held open so it cannot change before it runs.
#[derive(Debug)]
pub struct Verified {
    pub version: Version,
    path: PathBuf,
    /// Where Setup starts in: the profile folder, not the update folder.
    start_in: PathBuf,
    /// Read access, read-only sharing: no writer, no rename, no delete.
    _held: File,
}

impl Verified {
    /// Starts Setup (its wizard: no arguments, no standard streams), then
    /// lets the file go. If it does not start, the file is deleted.
    pub fn start(self) -> Result<(), Failure> {
        use std::process::Stdio;
        let started = std::process::Command::new(&self.path)
            .current_dir(&self.start_in)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Verified { path, _held: held, .. } = self;
        match started {
            Ok(_child) => Ok(()),
            Err(e) => {
                let code = e.raw_os_error();
                log!("update: Setup did not start ({}, os error {})", e.kind(), code.map_or(-1, i64::from));
                drop(held);
                let _ = std::fs::remove_file(&path);
                Err(if code.is_some_and(blocked) { Failure::Blocked } else { Failure::Start })
            }
        }
    }

    /// Where the checked Setup is (the tests).
    #[cfg(test)]
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// Lets the file go and deletes it (an update cancelled after the
    /// download).
    pub fn discard(self) {
        let Verified { path, _held: held, .. } = self;
        drop(held);
        let _ = std::fs::remove_file(&path);
    }
}

/// Windows' errors for a program refused by an antivirus (225,
/// `ERROR_VIRUS_INFECTED`), a policy (1260, `ERROR_ACCESS_DISABLED_BY_POLICY`)
/// or code integrity (4551, `ERROR_SYSTEM_INTEGRITY_POLICY_VIOLATION`, as
/// Smart App Control and WDAC report it).
fn blocked(os_error: i32) -> bool {
    matches!(os_error, 225 | 1260 | 4551)
}

/// Downloads Setup for `version` from the release in `repo` into
/// `<profile>\update\` and checks it (on a worker thread: it blocks for up
/// to minutes). `cancel` stops it between and during the requests.
pub fn fetch(version: Version, repo: &Repo, cancel: Arc<AtomicBool>, profile: &Path) -> Result<Verified, Failure> {
    let result = fetch_inner(version, repo, &cancel, profile);
    if let Err(f) = result.as_ref()
        && *f != Failure::Cancelled
    {
        log!("update download of {version} failed: {}", f.code());
    }
    result
}

fn fetch_inner(version: Version, repo: &Repo, cancel: &Arc<AtomicBool>, profile: &Path) -> Result<Verified, Failure> {
    steps(version, cancel, profile, |asset| get(&repo.file_url(version, asset.name()), asset, cancel))
}

/// The order that matters, with the requests passed in: the sums, then
/// Setup, its check, the cancel flag once more, and only then the disk.
fn steps(
    version: Version,
    cancel: &AtomicBool,
    profile: &Path,
    mut download: impl FnMut(Asset) -> Result<Vec<u8>, Failure>,
) -> Result<Verified, Failure> {
    let sums = download(Asset::Sums)?;
    let want = parse_sums(&sums, SETUP).ok_or(Failure::Sums)?;
    let setup = download(Asset::Setup)?;
    check_bytes(&setup, &want, MIN_SETUP)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(Failure::Cancelled);
    }
    keep(profile, version, &setup)
}

/// One GET of a release file (at `url`) from an allowed host: the body of a
/// 200, or why not.
fn get(url: &str, asset: Asset, cancel: &Arc<AtomicBool>) -> Result<Vec<u8>, Failure> {
    let limits = Limits {
        max_body: asset.max_body(),
        deadline: asset.deadline(),
        cancel: Some(cancel.clone()),
        hosts: Some(DOWNLOAD_HOSTS),
        ..Default::default()
    };
    let got = crate::net::get(url, &limits);
    answer_to(asset, got.map(|r| (r.status, r.body)))
}

/// What a request's answer means for `asset`. Failures are logged here.
fn answer_to(asset: Asset, got: Result<(u16, Vec<u8>), NetError>) -> Result<Vec<u8>, Failure> {
    match got {
        Ok((200, body)) => Ok(body),
        Ok((status, _)) => {
            log!("update download of {:?}: HTTP {status}", asset);
            Err(if status == 404 { asset.missing() } else { Failure::Network })
        }
        Err(NetError::Cancelled) => Err(Failure::Cancelled),
        Err(e) => {
            log!("update download of {:?}: {e}", asset);
            Err(if e == NetError::TooLarge { asset.missing() } else { Failure::Network })
        }
    }
}

/// The SHA-256 `SHA256SUMS.txt` gives for the Setup named `setup`: exactly
/// one line `<64 hex>  <setup>` or `<64 hex> *<setup>` (either case of hex,
/// LF or CRLF), the name compared exactly. Lines for other files (the other
/// architecture's Setup included) are passed over; a bad line for `setup`,
/// or two, is no answer.
fn parse_sums(text: &[u8], setup: &str) -> Option<[u8; 32]> {
    let text = std::str::from_utf8(text).ok()?;
    let mut found = None;
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some((hex, rest)) = line.split_once(' ') else { continue };
        let name = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'));
        if name != Some(setup) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(parse_hex(hex)?);
    }
    found
}

/// 64 hex digits as 32 bytes.
fn parse_hex(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Whether `bytes` are a Setup of at least `min` bytes with the SHA-256 `want`.
fn check_bytes(bytes: &[u8], want: &[u8; 32], min: usize) -> Result<(), Failure> {
    if bytes.len() < min || crate::crx::sha256(&[bytes]).as_ref() != Some(want) {
        return Err(Failure::Hash);
    }
    Ok(())
}

/// Writes checked bytes to a new file in `<profile>\update\`, then holds it
/// open read-only (read sharing only) and reads it back through that handle
/// to be sure it holds exactly those bytes. On any failure the file is
/// deleted again.
pub(super) fn keep(profile: &Path, version: Version, bytes: &[u8]) -> Result<Verified, Failure> {
    // Setup is started by this path; a relative one would be taken from
    // Taser's own working folder.
    if !profile.is_absolute() {
        log!("update: the profile folder is not an absolute path");
        return Err(Failure::Disk);
    }
    let folder = prepare_folder(profile)?;
    let path = folder.join(format!("taser-setup-{version}-{}.exe", std::process::id()));
    let fail = |what: &str, e: &std::io::Error, failure| {
        log!("update: Setup not {what} ({})", e.kind());
        // Never someone else's file of that name.
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&path);
        }
        failure
    };
    write_new(&path, bytes).map_err(|e| fail("written", &e, Failure::Disk))?;
    let held = hold(&path).map_err(|e| fail("opened again", &e, Failure::Disk))?;
    match matches_held(&held, bytes) {
        Ok(true) => Ok(Verified { version, path, start_in: profile.to_path_buf(), _held: held }),
        Ok(false) => {
            drop(held);
            Err(fail("the same when read back", &std::io::Error::other("changed"), Failure::Hash))
        }
        Err(e) => {
            drop(held);
            Err(fail("read back", &e, Failure::Disk))
        }
    }
}

/// `<profile>\update\`, made if missing and emptied; refused if it is a
/// link, a junction or a file.
fn prepare_folder(profile: &Path) -> Result<PathBuf, Failure> {
    let folder = profile.join(FOLDER);
    match std::fs::symlink_metadata(&folder) {
        Ok(m) if attributes(&m) & ATTR_REPARSE != 0 || !m.is_dir() => {
            log!("update: the update folder is a link or a file; not used");
            Err(Failure::Disk)
        }
        Ok(_) => {
            empty(&folder);
            Ok(folder)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&folder).map(|()| folder).map_err(|e| {
                log!("update: no update folder ({})", e.kind());
                Failure::Disk
            })
        }
        Err(e) => {
            log!("update: the update folder cannot be read ({})", e.kind());
            Err(Failure::Disk)
        }
    }
}

/// Empties `<profile>\update\` at start-up, best effort; a link or junction
/// in its place is left alone (and refused by `fetch`).
pub fn clean(profile: Option<&Path>) {
    let Some(profile) = profile else { return };
    let folder = profile.join(FOLDER);
    match std::fs::symlink_metadata(&folder) {
        Ok(m) if attributes(&m) & ATTR_REPARSE == 0 && m.is_dir() => empty(&folder),
        Ok(_) => log!("update: the update folder is a link or a file; left alone"),
        Err(_) => {}
    }
}

/// Deletes what is in `folder`, never following a link or junction in it
/// (those are removed themselves). What cannot be deleted (a Setup still
/// running from it) is logged and left for the next start.
fn empty(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let mut left = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(m) = std::fs::symlink_metadata(&path) else { continue };
        let attrs = attributes(&m);
        let removed = if attrs & ATTR_REPARSE != 0 {
            // The link itself, not what it points to.
            if attrs & ATTR_DIRECTORY != 0 { std::fs::remove_dir(&path) } else { std::fs::remove_file(&path) }
        } else if m.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        left += usize::from(removed.is_err());
    }
    if left > 0 {
        log!("update: {left} item(s) in the update folder not deleted");
    }
}

#[cfg(windows)]
fn attributes(m: &std::fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    m.file_attributes()
}

/// Other systems have no attributes: a link, from `symlink_metadata`, is
/// what Windows calls a reparse point.
#[cfg(not(windows))]
fn attributes(m: &std::fs::Metadata) -> u32 {
    let kind = m.file_type();
    (if kind.is_symlink() { ATTR_REPARSE } else { 0 }) | (if kind.is_dir() { ATTR_DIRECTORY } else { 0 })
}

/// Sharing read access only: while a handle with it is open, no other
/// handle may write, delete or rename the file (nor map it for writing).
#[cfg(windows)]
const READ_SHARING: u32 = windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0;

/// A new file (never an existing one) with `bytes`, synced and closed;
/// nobody else may write or delete it while it is written.
#[cfg(windows)]
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let mut f = OpenOptions::new().write(true).create_new(true).share_mode(READ_SHARING).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Other systems have no sharing modes: a new file only, synced and closed.
#[cfg(not(windows))]
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// `FILE_FLAG_OPEN_REPARSE_POINT`: open a link itself, do not follow it.
#[cfg(windows)]
const OPEN_REPARSE_POINT: u32 = windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT.0;

/// `path` opened for reading, sharing read access only. A symbolic link or
/// other reparse point put in the file's place after it was written is
/// opened as itself, not followed, and refused: the handle returned is the
/// file at that name, and (read sharing only) nothing can take the name
/// from it while it is held.
#[cfg(windows)]
fn hold(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let file = OpenOptions::new().read(true).share_mode(READ_SHARING).custom_flags(OPEN_REPARSE_POINT).open(path)?;
    // (The attributes of the open handle, not of the name: nothing to race.)
    if file.metadata()?.file_attributes() & ATTR_REPARSE != 0 {
        return Err(std::io::Error::other("a link, not the file"));
    }
    Ok(file)
}

/// Nothing on other systems keeps a file from being changed while it is
/// held, so no Setup is kept there (#86).
#[cfg(not(windows))]
fn hold(_: &Path) -> std::io::Result<File> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "a file cannot be held here"))
}

/// Whether the file behind `held` holds exactly `bytes`, read from its
/// start in chunks (equal bytes, so equal hash: no second copy is kept).
fn matches_held(mut held: &File, bytes: &[u8]) -> std::io::Result<bool> {
    held.seek(SeekFrom::Start(0))?;
    let mut chunk = vec![0u8; CHUNK];
    let mut at = 0;
    loop {
        let n = match held.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            return Ok(at == bytes.len());
        }
        if bytes.get(at..at + n) != Some(&chunk[..n]) {
            return Ok(false);
        }
        at += n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_dir;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    const HEX: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

    fn bytes_of(hex: &str) -> [u8; 32] {
        parse_hex(hex).unwrap()
    }

    #[test]
    fn the_sums_name_setup_on_one_line() {
        let want = bytes_of(HEX);
        for setup in [SETUP_X64, SETUP_ARM64] {
            for good in [
                format!("{HEX}  {setup}\n"),
                format!("{HEX} *{setup}"),
                format!("{HEX}  {setup}\r\n"),
                format!("{}  {setup}\n", HEX.to_uppercase()),
                format!("{HEX}  THIRD-PARTY-NOTICES.txt\n{HEX}  {setup}\n\n"),
                format!("garbage line\r\n{HEX}  taser.exe\r\n{HEX} *{setup}\r\n"),
            ] {
                assert_eq!(parse_sums(good.as_bytes(), setup), Some(want), "{good:?}");
            }
            for bad in [
                String::new(),
                "\n\n".to_string(),
                format!("{HEX}  {setup}\n{HEX}  {setup}\n"),
                format!("{HEX}  {setup}\n{HEX} *{setup}\n"),
                format!("{HEX}  {}\n", setup.to_uppercase()),
                format!("{HEX}  {setup}.bak\n"),
                format!("{HEX}  x{setup}\n"),
                format!("{HEX} {setup}\n"),
                format!("{HEX}   {setup}\n"),
                format!("{}  {setup}\n", &HEX[..63]),
                format!("{HEX}0  {setup}\n"),
                format!("{}g  {setup}\n", &HEX[..63]),
                format!(" {HEX}  {setup}\n"),
                format!("{HEX}  {setup} \n"),
                format!("{HEX}  {setup}\n{}  {setup}\n", &HEX[..10]),
            ] {
                assert_eq!(parse_sums(bad.as_bytes(), setup), None, "{bad:?}");
            }
            assert_eq!(parse_sums(&[0xff, 0xfe, b'a'], setup), None, "not UTF-8");
        }
    }

    /// A release's sums name both Setups: each build takes the line of its
    /// own, and a file that names only the other one is no answer.
    #[test]
    fn each_setup_is_found_by_its_own_name_only() {
        let other = "0".repeat(64);
        let both = format!("{HEX}  {SETUP_X64}\n{other}  {SETUP_ARM64}\n");
        assert_eq!(parse_sums(both.as_bytes(), SETUP_X64), Some(bytes_of(HEX)));
        assert_eq!(parse_sums(both.as_bytes(), SETUP_ARM64), Some(bytes_of(&other)));
        let reversed = format!("{other}  {SETUP_ARM64}\r\n{HEX} *{SETUP_X64}\r\n");
        assert_eq!(parse_sums(reversed.as_bytes(), SETUP_X64), Some(bytes_of(HEX)));
        assert_eq!(parse_sums(format!("{HEX}  {SETUP_ARM64}\n").as_bytes(), SETUP_X64), None);
        assert_eq!(parse_sums(format!("{HEX}  {SETUP_X64}\n").as_bytes(), SETUP_ARM64), None);
        // The release's sums with both Setups stay far under what is read.
        assert!(both.len() * 4 < MAX_SUMS);
    }

    #[test]
    fn each_build_fetches_the_setup_of_its_own_architecture() {
        assert_eq!(Arch::X64.setup(), "taser-setup.exe");
        assert_eq!(Arch::Arm64.setup(), "taser-setup-arm64.exe");
        assert_eq!(SETUP, Arch::BUILT.setup());
        #[cfg(target_arch = "x86_64")]
        assert_eq!((Arch::BUILT, SETUP), (Arch::X64, "taser-setup.exe"));
        #[cfg(target_arch = "aarch64")]
        assert_eq!((Arch::BUILT, SETUP), (Arch::Arm64, "taser-setup-arm64.exe"));
        assert_eq!(FILES, [SETUP, SUMS]);
        assert_eq!(Asset::Setup.name(), SETUP);
    }

    /// The release workflow builds each Setup under the name the update
    /// check of its architecture looks for, uploads it as that
    /// architecture's artifact, writes a line for it in the sums, and checks
    /// it against the size bounds here. Comment lines are skipped, so a
    /// comment that names a file cannot stand in for the step.
    #[test]
    fn the_release_ships_both_setups_by_these_names() {
        let workflow = include_str!("../../.github/workflows/release.yml");
        let lines: Vec<&str> = workflow.lines().map(str::trim).filter(|l| !l.starts_with('#')).collect();
        // The matrix entry of `arch`: its lines up to the next entry.
        let entry = |arch: &str| -> Vec<&str> {
            let start = lines.iter().position(|l| *l == format!("- arch: {arch}")).expect("a matrix entry");
            lines[start + 1..].iter().take_while(|l| !l.starts_with("- ")).copied().collect()
        };
        for (arch, runner, setup) in [("x64", "windows-latest", SETUP_X64), ("arm64", "windows-11-arm", SETUP_ARM64)] {
            let entry = entry(arch);
            assert!(entry.contains(&format!("setup: {setup}").as_str()), "{arch}: {entry:?}");
            assert!(entry.contains(&format!("runner: {runner}").as_str()), "{arch}: {entry:?}");
        }
        assert!(lines.contains(&"name: release-${{ matrix.arch }}"), "each build's artifact");
        for artifact in ["release-x64", "release-arm64"] {
            assert!(lines.contains(&format!("name: {artifact}").as_str()), "{artifact} downloaded");
        }
        let sums: Vec<&str> =
            lines.iter().filter(|l| l.contains("sha256sum ") && l.contains("> SHA256SUMS.txt")).copied().collect();
        assert_eq!(sums.len(), 1, "one step writes SHA256SUMS.txt: {sums:?}");
        let words: Vec<&str> = sums[0].split_whitespace().collect();
        let written = &words[words.iter().position(|w| *w == "sha256sum").unwrap() + 1..];
        assert_eq!(&written[..3], [SETUP_X64, SETUP_ARM64, ">"], "{}", sums[0]);
        for setup in [SETUP_X64, SETUP_ARM64] {
            assert!(lines.iter().any(|l| l.starts_with(&format!("out/release/{setup}"))), "{setup} uploaded");
        }
        assert!(
            lines.contains(
                &format!("min=$(({} * 1024)); max=$(({} * 1024 * 1024))", MIN_SETUP / 1024, MAX_SETUP >> 20).as_str()
            ),
            "the size bounds"
        );
    }

    #[test]
    fn addresses_come_from_the_repository_and_the_version_only() {
        let repo = Repo::parse("UtkukaanSCK/Taser-Browser").unwrap();
        let sums = repo.file_url(v("0.4.0"), Asset::Sums.name());
        assert_eq!(sums, "https://github.com/UtkukaanSCK/Taser-Browser/releases/download/v0.4.0/SHA256SUMS.txt");
        let setup = repo.file_url(v("10.20.300"), Asset::Setup.name());
        assert_eq!(setup, format!("https://github.com/UtkukaanSCK/Taser-Browser/releases/download/v10.20.300/{SETUP}"));
        let moved = Repo::parse("someone-else/new.name").unwrap().file_url(v("0.4.0"), SETUP_ARM64);
        assert_eq!(moved, "https://github.com/someone-else/new.name/releases/download/v0.4.0/taser-setup-arm64.exe");
        assert_eq!(FILES, [SETUP, SUMS]);
        for url in [sums, setup, moved] {
            let t = crate::net::parse_https(&url).unwrap();
            assert!(DOWNLOAD_HOSTS.contains(&t.host.as_str()) && t.port == 443, "{url}");
        }
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "needs CNG: no SHA-256 or test keys on other systems yet (#86)")]
    fn only_the_bytes_the_sums_name_pass() {
        let body = b"pretend setup".repeat(100);
        let want = crate::crx::sha256(&[&body]).unwrap();
        assert_eq!(check_bytes(&body, &want, 1), Ok(()));
        let mut changed = body.clone();
        changed[7] ^= 1;
        assert_eq!(check_bytes(&changed, &want, 1), Err(Failure::Hash));
        assert_eq!(check_bytes(&body, &bytes_of(HEX), 1), Err(Failure::Hash));
        // The hash right but too small to be Setup.
        assert_eq!(check_bytes(&body, &want, body.len() + 1), Err(Failure::Hash));
        const { assert!(MIN_SETUP < MAX_SETUP) };
    }

    #[test]
    fn failures_have_short_codes() {
        let all = [
            Failure::Network,
            Failure::Sums,
            Failure::Hash,
            Failure::Disk,
            Failure::Start,
            Failure::Blocked,
            Failure::Cancelled,
        ];
        let codes: Vec<_> = all.iter().map(|f| f.code()).collect();
        assert_eq!(codes, ["network", "sums", "hash", "disk", "start", "blocked", "cancelled"]);
        for code in [225, 1260, 4551] {
            assert!(blocked(code), "{code}");
        }
        for code in [0, 2, 5, 193, 740] {
            assert!(!blocked(code), "{code}");
        }
    }

    #[test]
    fn the_update_folder_is_made_and_emptied() {
        let profile = temp_dir("update-folder");
        let folder = prepare_folder(&profile).unwrap();
        assert_eq!(folder, profile.join(FOLDER));
        assert!(folder.is_dir());
        std::fs::write(folder.join("old.exe"), b"x").unwrap();
        std::fs::create_dir_all(folder.join("sub").join("deeper")).unwrap();
        std::fs::write(folder.join("sub").join("deeper").join("f"), b"x").unwrap();
        prepare_folder(&profile).unwrap();
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        std::fs::write(folder.join("left.exe"), b"x").unwrap();
        clean(Some(&profile));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        clean(None);
        // A file in the folder's place is refused, and left.
        std::fs::remove_dir(&folder).unwrap();
        std::fs::write(&folder, b"x").unwrap();
        assert_eq!(prepare_folder(&profile), Err(Failure::Disk));
        clean(Some(&profile));
        assert!(folder.is_file());
        let _ = std::fs::remove_dir_all(&profile);
    }

    /// A directory junction at `link` to `target` (no rights needed).
    fn junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows only: a junction or a Windows program")]
    fn a_junction_is_never_followed() {
        let profile = temp_dir("update-junction");
        let outside = temp_dir("update-junction-target");
        std::fs::write(outside.join("precious.txt"), b"keep me").unwrap();
        let folder = profile.join(FOLDER);
        assert!(junction(&folder, &outside), "mklink /J works without rights");
        // As the update folder itself: refused, and nothing behind it touched.
        assert_eq!(prepare_folder(&profile), Err(Failure::Disk));
        clean(Some(&profile));
        assert!(outside.join("precious.txt").is_file());
        // Inside the update folder: the junction goes, its target stays.
        std::fs::remove_dir(&folder).unwrap();
        std::fs::create_dir(&folder).unwrap();
        assert!(junction(&folder.join("inner"), &outside));
        clean(Some(&profile));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
        assert_eq!(std::fs::read(outside.join("precious.txt")).unwrap(), b"keep me");
        let _ = std::fs::remove_dir_all(&profile);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "holds Setup through Windows sharing modes (#86)")]
    fn a_kept_setup_cannot_change_until_it_is_let_go() {
        let profile = temp_dir("update-keep");
        let body = b"pretend setup".repeat(1000);
        let verified = keep(&profile, v("0.4.0"), &body).unwrap();
        let path = verified.path.clone();
        assert!(path.starts_with(profile.join(FOLDER)), "{}", path.display());
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("taser-setup-0.4.0-") && name.ends_with(".exe"), "{name}");
        assert_eq!(verified.start_in, profile);
        // Read: yes. Write, delete, rename: no.
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(OpenOptions::new().append(true).open(&path).is_err());
        assert!(std::fs::remove_file(&path).is_err());
        assert!(std::fs::rename(&path, path.with_extension("old")).is_err());
        drop(verified);
        // Let go, it is an ordinary file again.
        std::fs::remove_file(&path).unwrap();
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "holds Setup through Windows sharing modes (#86)")]
    fn a_kept_file_windows_will_not_run_is_a_start_failure() {
        // Not a program: Windows refuses it, nothing runs, and it is deleted.
        let profile = temp_dir("update-start");
        let body = b"not a program".repeat(100);
        let verified = keep(&profile, v("0.4.0"), &body).unwrap();
        let path = verified.path.clone();
        assert_eq!(verified.start(), Err(Failure::Start));
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "Windows only: a junction or a Windows program")]
    fn a_kept_program_starts_while_it_is_held() {
        // A copy of a harmless system program that prints a line and exits:
        // held with read-only sharing, Windows still runs it.
        let root = std::env::var_os("SystemRoot").expect("Windows sets SystemRoot");
        let program = std::fs::read(Path::new(&root).join("System32").join("hostname.exe")).unwrap();
        let profile = temp_dir("update-start-ok");
        let verified = keep(&profile, v("0.4.0"), &program).unwrap();
        let path = verified.path.clone();
        assert_eq!(verified.start(), Ok(()));
        // Let go: it can be deleted once the program has ended.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while std::fs::remove_file(&path).is_err() {
            assert!(std::time::Instant::now() < deadline, "the program did not end");
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "holds Setup through Windows sharing modes (#86)")]
    fn a_held_file_must_hold_exactly_the_checked_bytes() {
        let profile = temp_dir("update-readback");
        let path = profile.join("f.exe");
        let body: Vec<u8> = (0..(3 * CHUNK + 17)).map(|i| (i % 251) as u8).collect();
        write_new(&path, &body).unwrap();
        let held = hold(&path).unwrap();
        assert!(matches_held(&held, &body).unwrap());
        // Asked twice, it reads from the start again.
        assert!(matches_held(&held, &body).unwrap());
        let mut other = body.clone();
        other[2 * CHUNK + 5] ^= 1;
        assert!(!matches_held(&held, &other).unwrap(), "a changed byte");
        assert!(!matches_held(&held, &body[..body.len() - 1]).unwrap(), "the file is longer");
        let mut longer = body.clone();
        longer.push(0);
        assert!(!matches_held(&held, &longer).unwrap(), "the file is shorter");
        assert!(!matches_held(&held, &[]).unwrap());
        // write_new never replaces a file, and one being written is not shared for writing.
        assert_eq!(write_new(&path, b"x").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        drop(held);
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[cfg(windows)]
    #[test]
    fn a_link_in_the_files_place_is_not_held() {
        use std::os::windows::fs::symlink_file;
        let profile = temp_dir("update-link");
        let target = profile.join("target.exe");
        std::fs::write(&target, b"not what was checked").unwrap();
        let link = profile.join("link.exe");
        // A symbolic link needs a right (or Developer Mode) not every
        // account has: without it there is nothing to try.
        if symlink_file(&target, &link).is_err() {
            eprintln!("skipped: no right to make a symbolic link here");
            let _ = std::fs::remove_dir_all(&profile);
            return;
        }
        let err = hold(&link).expect_err("a link is refused, not followed");
        assert_ne!(err.kind(), std::io::ErrorKind::NotFound, "{err}");
        // Its target is as it was, and an ordinary file is still held.
        assert_eq!(std::fs::read(&target).unwrap(), b"not what was checked");
        assert!(hold(&target).is_ok());
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "holds Setup through Windows sharing modes (#86)")]
    fn a_discarded_setup_is_deleted() {
        let profile = temp_dir("update-discard");
        let verified = keep(&profile, v("0.4.0"), b"pretend setup").unwrap();
        let path = verified.path.clone();
        verified.discard();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn a_relative_profile_is_refused() {
        assert_eq!(keep(Path::new("relative"), v("0.4.0"), b"x").unwrap_err(), Failure::Disk);
        assert!(!Path::new("relative").exists());
    }

    /// A fake release for `steps`: what each request answers, and a record
    /// of what was asked.
    fn fake(
        sums: Result<Vec<u8>, Failure>,
        setup: Result<Vec<u8>, Failure>,
    ) -> impl FnMut(Asset) -> Result<Vec<u8>, Failure> {
        move |asset| match asset {
            Asset::Sums => sums.clone(),
            Asset::Setup => setup.clone(),
        }
    }

    fn sums_for(body: &[u8]) -> Vec<u8> {
        let hex: String = crate::crx::sha256(&[body]).unwrap().iter().map(|b| format!("{b:02x}")).collect();
        format!("{hex}  {SETUP}\n").into_bytes()
    }

    #[test]
    #[cfg_attr(not(windows), ignore = "needs CNG: no SHA-256 or test keys on other systems yet (#86)")]
    fn nothing_is_written_until_setup_is_checked() {
        let setup = vec![7u8; MIN_SETUP + 1];
        let no = AtomicBool::new(false);
        let written = |profile: &Path| profile.join(FOLDER).exists();
        for (name, sums, body, want) in [
            ("bad-sums", Ok(b"nothing here".to_vec()), Ok(setup.clone()), Failure::Sums),
            ("no-sums", Err(Failure::Sums), Ok(setup.clone()), Failure::Sums),
            ("sums-net", Err(Failure::Network), Ok(setup.clone()), Failure::Network),
            ("setup-net", Ok(sums_for(&setup)), Err(Failure::Network), Failure::Network),
            ("wrong-hash", Ok(sums_for(b"another file")), Ok(setup.clone()), Failure::Hash),
            ("too-small", Ok(sums_for(&setup[..10])), Ok(setup[..10].to_vec()), Failure::Hash),
            ("cancelled", Ok(sums_for(&setup)), Err(Failure::Cancelled), Failure::Cancelled),
        ] {
            let profile = temp_dir(&format!("update-steps-{name}"));
            assert_eq!(steps(v("0.4.0"), &no, &profile, fake(sums, body)).unwrap_err(), want, "{name}");
            assert!(!written(&profile), "{name}: nothing on disk");
            let _ = std::fs::remove_dir_all(&profile);
        }
        // Cancelled after both downloads: still nothing written.
        let profile = temp_dir("update-steps-late-cancel");
        let yes = AtomicBool::new(true);
        assert_eq!(
            steps(v("0.4.0"), &yes, &profile, fake(Ok(sums_for(&setup)), Ok(setup.clone()))).unwrap_err(),
            Failure::Cancelled
        );
        assert!(!written(&profile));
        // The sums are asked before Setup, and a sums failure asks no more.
        let mut asked = Vec::new();
        let _ = steps(v("0.4.0"), &no, &profile, |a| {
            asked.push(a);
            Err(Failure::Sums)
        });
        assert_eq!(asked, [Asset::Sums]);
        // All good: kept, under the version's name.
        let verified = steps(v("0.4.0"), &no, &profile, fake(Ok(sums_for(&setup)), Ok(setup.clone()))).unwrap();
        assert_eq!(std::fs::read(&verified.path).unwrap(), setup);
        drop(verified);
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn a_missing_or_huge_sums_file_is_a_sums_failure() {
        use NetError::*;
        assert_eq!(answer_to(Asset::Sums, Ok((200, b"x".to_vec()))), Ok(b"x".to_vec()));
        assert_eq!(answer_to(Asset::Sums, Ok((404, Vec::new()))), Err(Failure::Sums));
        assert_eq!(answer_to(Asset::Sums, Err(TooLarge)), Err(Failure::Sums));
        assert_eq!(answer_to(Asset::Setup, Ok((404, Vec::new()))), Err(Failure::Network));
        assert_eq!(answer_to(Asset::Setup, Err(TooLarge)), Err(Failure::Network));
        for asset in [Asset::Sums, Asset::Setup] {
            assert_eq!(answer_to(asset, Ok((500, Vec::new()))), Err(Failure::Network));
            assert_eq!(answer_to(asset, Ok((302, Vec::new()))), Err(Failure::Network));
            assert_eq!(answer_to(asset, Err(Timeout)), Err(Failure::Network));
            assert_eq!(answer_to(asset, Err(HostNotAllowed)), Err(Failure::Network));
            assert_eq!(answer_to(asset, Err(Cancelled)), Err(Failure::Cancelled));
        }
    }

    #[test]
    fn a_cancelled_download_stops_before_any_request() {
        let profile = temp_dir("update-cancel");
        let cancel = Arc::new(AtomicBool::new(true));
        let repo = Repo::parse("UtkukaanSCK/Taser-Browser").unwrap();
        assert_eq!(fetch(v("0.4.0"), &repo, cancel, &profile).unwrap_err(), Failure::Cancelled);
        assert!(!profile.join(FOLDER).exists());
        let _ = std::fs::remove_dir_all(&profile);
    }

    /// `cargo test update::download::tests::real_download -- --ignored --nocapture` (network).
    /// `XB_TEST_RELEASE` picks a published release (default 0.3.0, the first
    /// one with `SHA256SUMS.txt`), from the repository under its present name.
    #[test]
    #[ignore = "downloads a published Setup from GitHub"]
    fn real_download() {
        let profile = temp_dir("update-real");
        let version = v(&std::env::var("XB_TEST_RELEASE").unwrap_or_else(|_| "0.3.0".into()));
        let repo = Repo::parse("UtkukaanSCK/Taser-Browser").unwrap();
        let verified = fetch(version, &repo, Arc::new(AtomicBool::new(false)), &profile).unwrap();
        println!("{} checked at {}", verified.version, verified.path.display());
        drop(verified);
        let _ = std::fs::remove_dir_all(&profile);
    }
}
