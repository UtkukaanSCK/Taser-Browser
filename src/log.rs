//! The log: `log!` lines go to stderr and, once `init` has named the profile
//! folder, to `taser.log` there as well.
//!
//! - One line per call: `YYYY-MM-DD HH:MM:SSZ <message>` (UTC) in the file,
//!   `taser: <message>` on stderr. The message is cut to `MAX_LINE` bytes and
//!   its line breaks become spaces.
//! - The file is opened, appended to and closed for every line, under one
//!   lock in this process, so threads do not mix their lines and no handle
//!   stays open (a second start or the self-test may add to or delete it).
//! - Before a write, a file of `MAX_FILE` bytes or more is renamed over
//!   `taser.old.log`; if that fails and the file is still that big, the line
//!   goes to stderr only. Both files together stay near 1 MiB. The lock is
//!   this process's only: if two processes on one profile rotate at the same
//!   moment, one old file can be lost. That is accepted.
//! - Nothing here panics or logs its own failures.
//!
//! Without `init` (unit tests, no profile folder) only stderr is written.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

/// Writes one line to stderr and, after `log::init`, to `taser.log`. Takes
/// `format!` arguments; the "taser: " prefix on stderr is added here.
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::log::write(&::std::format!($($arg)*))
    };
}

/// The log file in the profile folder.
pub const FILE_NAME: &str = "taser.log";
/// The previous log file, replaced at each rotation.
pub const OLD_NAME: &str = "taser.old.log";
/// A log file this big is rotated before the next line.
const MAX_FILE: u64 = 512 * 1024;
/// Longer messages are cut (at a character boundary).
const MAX_LINE: usize = 2048;

/// The log file, set once by `init`.
static FILE: OnceLock<PathBuf> = OnceLock::new();
/// Held while a line is appended (and the file maybe rotated).
static LOCK: Mutex<()> = Mutex::new(());

/// Starts writing the log to `<dir>\taser.log` and writes the first line.
/// With no folder, the log stays on stderr.
pub fn init(dir: Option<&Path>) {
    let Some(dir) = dir else { return };
    // First run: the profile folder may not exist yet. If it cannot be
    // made, the appends fail and the lines go to stderr only.
    let _ = std::fs::create_dir_all(dir);
    if FILE.set(dir.join(FILE_NAME)).is_ok() {
        write(&format!("Taser {} started (pid {})", env!("CARGO_PKG_VERSION"), std::process::id()));
    }
}

/// The body of `log!`.
pub fn write(message: &str) {
    let line = one_line(message);
    // One write, so threads do not mix their lines; and not `eprintln!`,
    // which panics when stderr fails.
    let _ = std::io::stderr().write_all(stderr_line(&line).as_bytes());
    write_to(FILE.get().map(PathBuf::as_path), now_secs(), &line);
}

/// A line as stderr gets it.
fn stderr_line(line: &str) -> String {
    format!("taser: {line}\n")
}

/// Appends `line` (already made one line) to the log file, if there is one,
/// stamped with `secs`.
fn write_to(path: Option<&Path>, secs: u64, line: &str) {
    let Some(path) = path else { return };
    let _held = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = append(path, &format!("{} {line}\n", stamp(secs)), MAX_FILE);
}

/// `message` cut to `MAX_LINE` bytes, with line breaks as spaces.
fn one_line(message: &str) -> String {
    let mut end = message.len().min(MAX_LINE);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message[..end].replace(['\r', '\n'], " ")
}

/// Appends `line` to `path`, first renaming a file of `max` bytes or more
/// over `taser.old.log` next to it.
fn append(path: &Path, line: &str, max: u64) -> std::io::Result<()> {
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    if size(path) >= max && std::fs::rename(path, path.with_file_name(OLD_NAME)).is_err() && size(path) >= max {
        return Err(std::io::Error::other("log file full and not rotated"));
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// `secs` since 1970-01-01 UTC as `YYYY-MM-DD HH:MM:SSZ`.
fn stamp(secs: u64) -> String {
    let (y, m, d) = civil(secs / 86_400);
    let t = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", t / 3600, t % 3600 / 60, t % 60)
}

/// Days since 1970-01-01 as a (year, month, day) of the Gregorian calendar
/// (H. Hinnant's `civil_from_days`, for days on or after the epoch).
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + u64::from(m <= 2), m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_dir;

    #[test]
    fn stamps_are_utc_dates() {
        assert_eq!(stamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(stamp(86_399), "1970-01-01 23:59:59Z");
        assert_eq!(stamp(951_782_400), "2000-02-29 00:00:00Z");
        assert_eq!(stamp(951_868_800), "2000-03-01 00:00:00Z");
        assert_eq!(stamp(1_709_164_800 + 3_723), "2024-02-29 01:02:03Z");
        assert_eq!(stamp(4_107_542_399), "2100-02-28 23:59:59Z");
        assert_eq!(stamp(4_107_542_400), "2100-03-01 00:00:00Z");
        assert_eq!(stamp(946_684_799), "1999-12-31 23:59:59Z");
        assert_eq!(stamp(1_796_342_400), "2026-12-04 00:00:00Z");
    }

    #[test]
    fn lines_are_one_line_and_cut() {
        assert_eq!(one_line("a\r\nb\nc\rd"), "a  b c d");
        assert_eq!(one_line(&"x".repeat(5000)).len(), MAX_LINE);
        // A two-byte character across the limit is left out whole.
        let s = format!("{}é", "x".repeat(MAX_LINE - 1));
        assert_eq!(one_line(&s), "x".repeat(MAX_LINE - 1));
        assert_eq!(one_line("ğüşiöç"), "ğüşiöç");
    }

    #[test]
    fn a_full_file_is_rotated() {
        let dir = temp_dir("log-rotate");
        let (file, old) = (dir.join(FILE_NAME), dir.join(OLD_NAME));
        append(&file, "one\n", 8).unwrap();
        append(&file, "two\n", 8).unwrap();
        assert!(!old.exists());
        // 8 bytes now: the next line starts a new file.
        append(&file, "three\n", 8).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "one\ntwo\n");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "three\n");
        // The old file is replaced, not appended to.
        append(&file, "four\n", 8).unwrap();
        append(&file, "five\n", 8).unwrap();
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "three\nfour\n");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "five\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_file_that_cannot_be_rotated_is_left_alone() {
        let dir = temp_dir("log-stuck");
        let file = dir.join(FILE_NAME);
        std::fs::write(&file, "full\n").unwrap();
        // A folder in the way of the rename.
        std::fs::create_dir(dir.join(OLD_NAME)).unwrap();
        std::fs::write(dir.join(OLD_NAME).join("x"), "x").unwrap();
        assert!(append(&file, "more\n", 4).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "full\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lines_are_stamped_in_the_file_and_prefixed_on_stderr() {
        let dir = temp_dir("log-write");
        let file = dir.join(FILE_NAME);
        write_to(Some(&file), 0, &one_line("first\nline"));
        write_to(Some(&file), 951_782_400 + 61, &one_line("second"));
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "1970-01-01 00:00:00Z first line\n2000-02-29 00:01:01Z second\n"
        );
        assert_eq!(stderr_line(&one_line("second")), "taser: second\n");
        write_to(None, 0, "nowhere");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_init_nothing_is_written_to_a_file() {
        write("a line for stderr only");
        assert!(FILE.get().is_none());
    }
}
