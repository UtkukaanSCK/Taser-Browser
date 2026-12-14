//! The log: `log!` lines go to stderr and, once `init` has named the profile
//! folder, to `taser.log` there as well.
//!
//! - One line per call: `YYYY-MM-DD HH:MM:SSZ <message>` (UTC) in the file,
//!   `taser: <message>` on stderr. The message is cut to `MAX_LINE` bytes and
//!   its line breaks and other control characters become spaces.
//! - Every `log!` line is passed through `redact` first, for the file and
//!   stderr alike, and so is the file copy of a panic's line (stderr shows a
//!   panic as Rust prints it): addresses become `<url>` and the user's
//!   folder `%USERPROFILE%`
//!   (also in its short 8.3 form; a local app data folder outside it
//!   becomes `%LOCALAPPDATA%`).
//!   Page titles cannot be recognised, so no call site passes one (nor typed
//!   text, a bookmark or a history entry). There is no switch to turn it off.
//!   A panic's message is arbitrary text: only its addresses and folders are
//!   hidden, and the string a slicing panic quotes (`hide_quoted`).
//! - The file is opened, appended to and closed for every line, under one
//!   lock in this process, so threads do not mix their lines and no handle
//!   stays open (a second start or the self-test may add to or delete it).
//! - Before a write, a file of `MAX_FILE` bytes or more is renamed over
//!   `taser.old.log`; if that fails and the file is still that big, the line
//!   goes to stderr only. Both files together stay near 1 MiB. The lock is
//!   this process's only: if two processes on one profile rotate at the same
//!   moment, one old file can be lost. That is accepted.
//! - Nothing here panics or logs its own failures.
//! - `install_panic_hook` writes a panic's place, thread and message to the
//!   file, redacted, before Rust's own hook prints it to stderr and
//!   `panic = "abort"` ends a release build.
//!
//! Without `init` (unit tests, no profile folder) only stderr is written.

use std::borrow::Cow;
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

/// Address prefixes `redact` hides, as well as anything with `://`.
const URL_PREFIXES: [&str; 8] = ["data:", "javascript:", "mailto:", "about:", "blob:", "view-source:", "xb:", "file:"];
/// Quotes and punctuation that may follow an address: kept after `<url>`.
const TRAILING: [char; 8] = ['"', '\'', ',', ';', '.', ':', '!', '?'];
/// Brackets: a closing one ends an address only when the address does not
/// open it too (`(https://a/b)` but `javascript:f(1)`).
const BRACKETS: [(char, char); 4] = [('(', ')'), ('[', ']'), ('{', '}'), ('<', '>')];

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
    // Read the folders to hide now, before `FILE` is set: the panic hook
    // only reads them once they are there, so a panic while they are first
    // read (here) cannot re-enter that read and hang.
    let _ = folders();
    if FILE.set(dir.join(FILE_NAME)).is_ok() {
        write(&format!("Taser {} started (pid {})", env!("CARGO_PKG_VERSION"), std::process::id()));
    }
}

/// The body of `log!`.
pub fn write(message: &str) {
    let line = format_line(message, folders());
    // One write, so threads do not mix their lines; and not `eprintln!`,
    // which panics when stderr fails. (The tests go through `eprint!`,
    // which their harness captures.)
    #[cfg(not(test))]
    let _ = std::io::stderr().write_all(stderr_line(&line).as_bytes());
    #[cfg(test)]
    eprint!("{}", stderr_line(&line));
    write_to(FILE.get().map(PathBuf::as_path), now_secs(), &line);
}

/// `message` redacted (hiding `folders`), then made one line of at most
/// `MAX_LINE` bytes: in that order, so a cut never leaves part of an
/// address behind.
fn format_line(message: &str, folders: &[Folder]) -> String {
    one_line(&redact(message, folders))
}

/// A line as stderr gets it.
fn stderr_line(line: &str) -> String {
    format!("taser: {line}\n")
}

/// A line as the file gets it.
fn file_line(secs: u64, line: &str) -> String {
    format!("{} {line}\n", stamp(secs))
}

/// Appends `line` (already cleaned) to the log file, if there is one,
/// stamped with `secs`.
fn write_to(path: Option<&Path>, secs: u64, line: &str) {
    let Some(path) = path else { return };
    let _held = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = append(path, &file_line(secs, line), MAX_FILE);
}

/// Writes every panic, redacted, to the log file, then runs the hook in
/// place before (Rust's own: it prints the panic to stderr as it is, with
/// `RUST_BACKTRACE` honoured). Call it once, right after `init`.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // The file first. Should `write_panic` itself panic, Rust stops
        // with "panicked while processing panic" and `previous` never runs.
        write_panic(info);
        previous(info);
    }));
}

/// `panic at <file>:<line>:<col> in thread <name>: <message>`.
fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    let place = info.location().map_or_else(|| "an unknown place".to_string(), |l| l.to_string());
    let thread = std::thread::current();
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(no message)");
    let message = hide_quoted(message);
    format!("panic at {place} in thread {}: {message}", thread.name().unwrap_or("(unnamed)"))
}

/// Where Rust's own string panics quote the string, in the standard
/// library's `str::slice_error_fail` as older toolchains word it: "byte
/// index N is out of bounds of `<the string>`", "... is not a char boundary;
/// it is inside 'c' (bytes a..b) of `<the string>`", "begin <= end (a <= b)
/// when slicing `<the string>`". It may be a page title or typed text.
const QUOTE_MARKS: [&str; 2] = [" of `", " when slicing `"];

/// `message` with the string Rust's slicing panics quote replaced by
/// `<text>`: from the first quote mark to the last backtick, so a quoted
/// string with backticks or line breaks of its own goes whole; with no
/// closing backtick, everything after the mark.
fn hide_quoted(message: &str) -> Cow<'_, str> {
    let Some(from) = QUOTE_MARKS.iter().filter_map(|m| message.find(m).map(|at| at + m.len())).min() else {
        return message.into();
    };
    match message.rfind('`') {
        Some(to) if to >= from => format!("{}<text>{}", &message[..from], &message[to..]).into(),
        _ => format!("{}<text>", &message[..from]).into(),
    }
}

/// Appends a panic's line, redacted, to the log file at once (nothing
/// without `init`). The lock is taken only if it is free and sound: the
/// panic may have come from inside `log!`, on this very thread, and must not
/// wait for itself. If another thread holds it while rotating the file, the
/// line can be lost; that is accepted.
fn write_panic(info: &std::panic::PanicHookInfo<'_>) {
    let Some(path) = FILE.get() else { return };
    // Never `folders()` here: `init` has read them before setting `FILE`,
    // and a first read from a panic could re-enter one the panic cut short.
    let folders = FOLDERS.get().map_or(&[][..], Vec::as_slice);
    let line = format_line(&panic_message(info), folders);
    let _held = LOCK.try_lock().ok();
    let _ = append(path, &file_line(now_secs(), &line), MAX_FILE);
}

/// `message` cut to `MAX_LINE` bytes, with line breaks and other control
/// characters as spaces.
fn one_line(message: &str) -> String {
    let mut end = message.len().min(MAX_LINE);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    message[..end].replace(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'), " ")
}

/// A folder `redact` hides, and what it puts in its place.
type Folder = (String, &'static str);

/// The folders to hide, read once by `folders()`.
static FOLDERS: OnceLock<Vec<Folder>> = OnceLock::new();

/// The folders to hide, read on the first call.
fn folders() -> &'static [Folder] {
    FOLDERS.get_or_init(|| {
        let var = |name| std::env::var(name).ok();
        known_folders(var("USERPROFILE"), var("LOCALAPPDATA"), short_path)
    })
}

/// The user's folder and the local app data folder if it is not inside the
/// user's, each also in its short (8.3) form if it has another.
fn known_folders(home: Option<String>, local: Option<String>, short: impl Fn(&str) -> Option<String>) -> Vec<Folder> {
    let mut out = Vec::new();
    let mut add = |folder: String, mark: &'static str| {
        if let Some(s) = below_root(short(&folder))
            && folder_at(&s, &folder) != Some(s.len())
        {
            out.push((s, mark));
        }
        out.push((folder, mark));
    };
    let home = below_root(home);
    if let Some(home) = &home {
        add(home.clone(), "%USERPROFILE%");
    }
    if let Some(local) = below_root(local)
        && !home.as_deref().is_some_and(|h| folder_at(&local, h).is_some())
    {
        add(local, "%LOCALAPPDATA%");
    }
    out
}

/// A folder without trailing separators; none if it is not below a root
/// (hiding `C:\` would hide every path).
fn below_root(value: Option<String>) -> Option<String> {
    let value = value?;
    let folder = value.trim_end_matches(['\\', '/']);
    let below = folder.trim_start_matches(['\\', '/']).contains(['\\', '/']);
    below.then(|| folder.to_string())
}

/// The short (8.3) form of an existing path, as Windows gives it.
#[cfg(windows)]
fn short_path(long: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    use windows::core::HSTRING;
    let long = HSTRING::from(long);
    let mut buf = vec![0u16; 1024];
    // SAFETY: `long` is a NUL-terminated wide string that outlives the
    // call, and the buffer goes in as a slice, so the length Windows is
    // told is the length it may write.
    let n = unsafe { GetShortPathNameW(&long, Some(&mut buf)) } as usize;
    // 0 is a failure; a length at or above the buffer's means it was too
    // small (the needed size, with its NUL).
    (n > 0 && n < buf.len()).then(|| String::from_utf16_lossy(&buf[..n]))
}

/// Other systems have no short form of a path.
#[cfg(not(windows))]
fn short_path(_: &str) -> Option<String> {
    None
}

/// `line` with every address replaced by `<url>` and each of `folders`
/// (from `folders()`: the user's, and local app data when it is elsewhere)
/// by its mark. A line with neither is returned as it is.
fn redact<'a>(line: &'a str, folders: &[Folder]) -> Cow<'a, str> {
    let homed = replace_folders(line, folders);
    let text = homed.as_deref().unwrap_or(line);
    match replace_urls(text) {
        Some(done) => Cow::Owned(done),
        None => homed.map_or(Cow::Borrowed(line), Cow::Owned),
    }
}

/// `line` with each of `folders` in it (any case, either slash) replaced by
/// its mark; none if there was none.
fn replace_folders(line: &str, folders: &[Folder]) -> Option<String> {
    let separator = |c: char| matches!(c, '\\' | '/');
    let mut out = String::new();
    let (mut at, mut copied, mut found) = (0, 0, false);
    // Whether the character before `at` is a separator: a folder that
    // starts with one (`\\server\users\pc`) is only tried at the start of
    // a run of them, as `folder_at` takes the whole run. Else a long run
    // would be read again from each of its characters.
    let mut after_separator = false;
    while let Some(c) = line[at..].chars().next() {
        let hit = folders.iter().find_map(|(f, mark)| {
            if after_separator && f.starts_with(separator) {
                return None;
            }
            folder_at(&line[at..], f).map(|len| (len, *mark))
        });
        if let Some((len, mark)) = hit {
            out.push_str(&line[copied..at]);
            out.push_str(mark);
            at += len;
            copied = at;
            found = true;
            after_separator = line[..at].ends_with(separator);
        } else {
            at += c.len_utf8();
            after_separator = separator(c);
        }
    }
    found.then(|| {
        out.push_str(&line[copied..]);
        out
    })
}

/// The byte length of `home` at the start of `s`, if it is there and not
/// just the start of a longer name (`C:\Users\pc` in `C:\Users\pcx` or
/// `C:\Users\pc.old`). Letters are compared upper-cased, as NTFS does.
fn folder_at(s: &str, home: &str) -> Option<usize> {
    let fold = |c: char| c.to_uppercase().next().unwrap_or(c);
    // A run of slashes, either way, is one separator: a path printed with
    // `{:?}` doubles every backslash.
    let separator = |c: char| matches!(c, '\\' | '/');
    let mut chars = s.char_indices().peekable();
    let mut wanted = home.chars().peekable();
    while let Some(h) = wanted.next() {
        let (_, c) = chars.next()?;
        if separator(h) {
            if !separator(c) {
                return None;
            }
            while wanted.next_if(|&n| separator(n)).is_some() {}
            while chars.next_if(|&(_, n)| separator(n)).is_some() {}
        } else if fold(c) != fold(h) {
            return None;
        }
    }
    let Some((end, next)) = chars.next() else { return Some(s.len()) };
    let continues = match next {
        // A full stop ending a sentence is not part of the name.
        '.' => chars.next().is_some_and(|(_, c)| !c.is_whitespace()),
        c => c.is_alphanumeric() || matches!(c, '_' | '-'),
    };
    (!continues).then_some(end)
}

/// `text` with each address in it replaced by `<url>`; none if there was
/// none. An address runs from its scheme to the end of its space-separated
/// token, less the closing quotes and punctuation. Control characters
/// (tabs and line breaks too) do not end a token: one inside an address
/// must not leave its tail visible.
fn replace_urls(text: &str) -> Option<String> {
    let separates = |c: char| c.is_whitespace() && !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}');
    let mut out = String::new();
    let (mut at, mut copied, mut found) = (0, 0, false);
    while at < text.len() {
        let rest = &text[at..];
        at += rest.len() - rest.trim_start_matches(separates).len();
        let rest = &text[at..];
        let len = rest.find(separates).unwrap_or(rest.len());
        if let Some((from, to)) = url_in(&rest[..len]) {
            out.push_str(&text[copied..at + from]);
            out.push_str("<url>");
            copied = at + to;
            found = true;
        }
        at += len;
    }
    found.then(|| {
        out.push_str(&text[copied..]);
        out
    })
}

/// Where the address in `token` starts and ends, if it has one: at a
/// scheme followed by `://`, or at one of `URL_PREFIXES` that does not
/// continue a word and has something after it.
fn url_in(token: &str) -> Option<(usize, usize)> {
    let scheme_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.');
    // ASCII lowercasing keeps every byte offset.
    let lower = token.to_ascii_lowercase();
    let mut start = lower.find("://").map(|p| {
        let before = lower[..p].char_indices().rev().find(|&(_, c)| !scheme_char(c));
        before.map_or(0, |(q, c)| q + c.len_utf8())
    });
    for prefix in URL_PREFIXES {
        let found = lower.match_indices(prefix).map(|(p, _)| p).find(|&p| {
            let starts_word = !lower[..p].chars().next_back().is_some_and(scheme_char);
            starts_word && trim_closers(&token[p..]).len() > prefix.len()
        });
        if let Some(p) = found {
            start = Some(start.map_or(p, |s| s.min(p)));
        }
    }
    let from = start?;
    let to = from + trim_closers(&token[from..]).len();
    (to > from).then_some((from, to))
}

/// `s` without the quotes, punctuation and unmatched closing brackets at
/// its end.
fn trim_closers(s: &str) -> &str {
    let (mut open, mut close) = ([0usize; 4], [0usize; 4]);
    for c in s.chars() {
        for (i, &(o, cl)) in BRACKETS.iter().enumerate() {
            open[i] += usize::from(c == o);
            close[i] += usize::from(c == cl);
        }
    }
    let mut end = s.len();
    while let Some(c) = s[..end].chars().next_back() {
        let trim = match BRACKETS.iter().position(|&(_, cl)| cl == c) {
            Some(i) if close[i] > open[i] => {
                close[i] -= 1;
                true
            }
            Some(_) => false,
            None => TRAILING.contains(&c),
        };
        if !trim {
            break;
        }
        end -= c.len_utf8();
    }
    &s[..end]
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
        write_to(Some(&file), 0, &format_line("first\nline", &pc()));
        let second = format_line("second (https://example.com/a) in C:\\Users\\Pc\\x", &pc());
        write_to(Some(&file), 951_782_400 + 61, &second);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "1970-01-01 00:00:00Z first line\n2000-02-29 00:01:01Z second (<url>) in %USERPROFILE%\\x\n"
        );
        assert_eq!(file_line(0, "x"), "1970-01-01 00:00:00Z x\n");
        assert_eq!(stderr_line(&format_line("second http://a.example", &[])), "taser: second <url>\n");
        write_to(None, 0, "nowhere");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn addresses_are_hidden_before_the_line_is_cut() {
        let url = "https://secret.example/private/path";
        // The address starts before the cut and ends after it.
        for pad in [MAX_LINE - 20, MAX_LINE - 8, MAX_LINE - 5, MAX_LINE - 1] {
            let line = format_line(&format!("{} {url} tail", "x".repeat(pad)), &pc());
            assert!(line.len() <= MAX_LINE, "{pad}");
            assert!(!line.contains("https") && !line.contains("secret"), "{pad}: {line}");
        }
        let line = format_line(&format!("{} https://secret.example/p", "x".repeat(2040)), &pc());
        assert!(!line.contains("https") && !line.contains("secret"), "{line}");
        let line = format_line(&format!("{} {url}", "x".repeat(MAX_LINE - 10)), &pc());
        assert!(line.ends_with(" <url>"), "{line}");
    }

    #[test]
    fn a_control_character_inside_an_address_does_not_split_it() {
        for c in ['\0', '\x1b', '\x7f', '\u{85}', '\u{2028}'] {
            let line = format_line(&format!("load https://a.example/{c}secret/path failed"), &[]);
            assert_eq!(line, "load <url> failed", "{c:?}");
        }
    }

    #[test]
    fn control_characters_become_spaces() {
        assert_eq!(one_line("a\0b\x1b[31mc\td\u{85}e\u{2028}f\u{2029}g\x7f"), "a b [31mc d e f g ");
    }

    fn pc() -> Vec<Folder> {
        vec![("C:\\Users\\Pc".into(), "%USERPROFILE%")]
    }

    fn urls(line: &str) -> String {
        redact(line, &[]).into_owned()
    }

    #[test]
    fn every_address_form_is_hidden() {
        for url in [
            "https://example.com/a?b=c#d",
            "http://example.com",
            "HTTPS://EXAMPLE.COM/",
            "ftp://x.y/z",
            "chrome-extension://abcdefghijklmnopabcdefghijklmnop/popup.html",
            "ws://127.0.0.1:9/",
            "data:text/html,<b>hi</b>",
            "javascript:alert(1)",
            "JavaScript:void(0)",
            "mailto:someone@example.com",
            "about:blank",
            "blob:https://example.com/0f1e",
            "view-source:https://example.com/",
            "xb:newtab",
            "file:///C:/secret/notes.txt",
            "FILE:C:/x",
        ] {
            assert_eq!(urls(&format!("could not load {url} now")), "could not load <url> now", "{url}");
            assert_eq!(urls(url), "<url>", "{url}");
        }
    }

    #[test]
    fn quotes_and_brackets_around_an_address_stay() {
        assert_eq!(urls(r#"failed: Net("https://a.example/x?y=1")"#), r#"failed: Net("<url>")"#);
        assert_eq!(urls("(https://a.example/x)."), "(<url>).");
        assert_eq!(urls("'about:blank',"), "'<url>',");
        assert_eq!(urls("<https://a.example>"), "<<url>>");
        assert_eq!(urls("[mailto:a@b.c];"), "[<url>];");
        assert_eq!(urls("url=https://a.example/x: refused"), "url=<url>: refused");
        assert_eq!(urls("éhttps://a.example"), "é<url>");
        assert_eq!(urls("two https://a.example and data:x"), "two <url> and <url>");
        assert_eq!(urls(r#"Net("data:x")"#), r#"Net("<url>")"#);
        assert_eq!(urls("https://a.example,https://b.example"), "<url>");
        assert_eq!(urls("http://[::1]/"), "<url>");
        assert_eq!(urls("http://[::1]:8080/x]"), "<url>]");
        assert_eq!(urls("the page at https://a.example/x"), "the page at <url>");
        assert_eq!(urls("line\nhttps://a.example\tafter"), "line\n<url>");
    }

    #[test]
    fn words_that_only_look_like_schemes_stay() {
        for line in [
            "cannot clear browsing data: access denied",
            "file: missing; about: nothing",
            "data:",
            "the data: (none)",
            "metadata:x and roundabout:y",
            "extension abcdefghijklmnopabcdefghijklmnop 1.2.3 installed from the Chrome Web Store",
            "tab 3: no zoom events: 0x80004005",
            "Taser 0.3.1 started (pid 12)",
            "C:\\Users\\other\\x.json is unreadable (syntax error at line 1 column 2); moved to .corrupt",
            "",
            "  spaced   out\ttext ",
        ] {
            assert!(matches!(redact(line, &pc()), Cow::Borrowed(s) if s == line), "{line}");
        }
    }

    #[test]
    fn the_user_folder_is_hidden_in_paths() {
        let home = pc();
        let hide = |line: &str| redact(line, &home).into_owned();
        assert_eq!(
            hide("cannot read c:\\users\\pc\\AppData\\Local\\Taser\\history.jsonl: denied"),
            "cannot read %USERPROFILE%\\AppData\\Local\\Taser\\history.jsonl: denied"
        );
        assert_eq!(hide("C:/Users/PC/Downloads"), "%USERPROFILE%/Downloads");
        assert_eq!(hide("\\\\?\\C:\\Users\\Pc\\x"), "\\\\?\\%USERPROFILE%\\x");
        assert_eq!(hide("(C:\\Users\\Pc)"), "(%USERPROFILE%)");
        assert_eq!(hide("C:\\Users\\Pcx\\a and C:\\Users\\Pc.old"), "C:\\Users\\Pcx\\a and C:\\Users\\Pc.old");
        assert_eq!(hide("a C:\\Users\\Pc\\1 b C:\\Users\\Pc\\2"), "a %USERPROFILE%\\1 b %USERPROFILE%\\2");
        let turkish = redact("C:\\USERS\\ÜMIT ŞEN\\x", &[("C:\\Users\\ümit şen".into(), "%USERPROFILE%")]);
        assert_eq!(turkish, "%USERPROFILE%\\x");
        // Compared upper-cased, as NTFS does: dotless ı matches I.
        let dotless = redact("C:\\USERS\\ILIK\\x", &[("C:\\Users\\ılık".into(), "%USERPROFILE%")]);
        assert_eq!(dotless, "%USERPROFILE%\\x");
        // A full stop ending a sentence is not part of the name.
        assert_eq!(hide("saved in C:\\Users\\Pc. Done"), "saved in %USERPROFILE%. Done");
        assert_eq!(hide("saved in C:\\Users\\Pc."), "saved in %USERPROFILE%.");
        // Both at once: the path inside a file address is hidden with it.
        assert_eq!(hide("file:///C:/Users/Pc/a.txt at C:\\Users\\Pc\\b"), "<url> at %USERPROFILE%\\b");
        // A path printed with `{:?}` has every backslash doubled.
        let debug = format!("{:?}", std::path::Path::new("C:\\Users\\Pc\\AppData\\x.json"));
        assert_eq!(hide(&format!("open {debug} failed")), "open \"%USERPROFILE%\\\\AppData\\\\x.json\" failed");
        assert_eq!(hide("C:\\\\Users\\\\Pc"), "%USERPROFILE%");
        assert_eq!(hide("C:/\\Users//Pc\\/x"), "%USERPROFILE%\\/x", "slashes of both kinds, in runs");
        // ... and still not just the start of a longer name.
        assert_eq!(hide("C:\\\\Users\\\\Pcx\\\\a"), "C:\\\\Users\\\\Pcx\\\\a");
        assert_eq!(hide("C:\\Users"), "C:\\Users", "a part of the folder is not the folder");
    }

    #[test]
    fn a_folder_that_starts_with_a_separator_is_quick_on_long_runs() {
        // A profile on a share (`\\server\users\pc`) against a line of
        // nothing but backslashes: each run is read once, not once per
        // character.
        let unc = [("\\\\server\\users\\pc".to_string(), "%USERPROFILE%")];
        let line = format!("{}x", "\\".repeat(100_000));
        let started = std::time::Instant::now();
        assert!(matches!(redact(&line, &unc), Cow::Borrowed(_)));
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "{:?}", started.elapsed());
        // And it is still found, also after other separators.
        assert_eq!(redact("at \\\\server\\users\\pc\\x", &unc), "at %USERPROFILE%\\x");
        assert_eq!(redact("a/\\\\server\\users\\pc", &unc), "a%USERPROFILE%");
    }

    #[test]
    fn rusts_slicing_panics_do_not_quote_the_string() {
        for (said, hidden) in [
            (
                "byte index 1 is not a char boundary; it is inside 'ş' (bytes 0..2) of `şifre: hidden`",
                "byte index 1 is not a char boundary; it is inside 'ş' (bytes 0..2) of `<text>`",
            ),
            ("byte index 500 is out of bounds of `hidden`[...]", "byte index 500 is out of bounds of `<text>`[...]"),
            ("begin <= end (4 <= 2) when slicing `hidden words`", "begin <= end (4 <= 2) when slicing `<text>`"),
            // Backticks and line breaks inside the quote go with it.
            ("byte index 9 is out of bounds of `a ` of `b\nc`", "byte index 9 is out of bounds of `<text>`"),
        ] {
            assert_eq!(hide_quoted(said), hidden);
        }
        // A mark with no closing backtick: everything after it goes.
        assert_eq!(hide_quoted("byte index 3 is out of bounds of `hidden"), "byte index 3 is out of bounds of `<text>");
        assert_eq!(hide_quoted("one of `"), "one of `<text>");
        // Other messages stay as they are.
        for plain in ["child gave up", "called `Option::unwrap()` on a `None` value", "one of them", ""] {
            assert!(matches!(hide_quoted(plain), Cow::Borrowed(s) if s == plain), "{plain}");
        }
    }

    #[test]
    fn the_short_user_folder_and_local_app_data_are_hidden_too() {
        let short = |long: &str| match long {
            "C:\\Users\\Utku Kaan" => Some("C:\\Users\\UTKUKA~1".to_string()),
            "D:\\App Data\\Local" => Some("D:\\APPDAT~1\\Local".to_string()),
            _ => None,
        };
        let folders = known_folders(Some("C:\\Users\\Utku Kaan".into()), Some("D:\\App Data\\Local".into()), short);
        let hide = |line: &str| redact(line, &folders).into_owned();
        assert_eq!(hide("C:\\Users\\UTKUKA~1\\AppData\\Local\\Taser"), "%USERPROFILE%\\AppData\\Local\\Taser");
        assert_eq!(hide("c:\\users\\utkuka~1\\AppData\\Local\\Temp\\x"), "%USERPROFILE%\\AppData\\Local\\Temp\\x");
        assert_eq!(hide("C:\\Users\\Utku Kaan\\x"), "%USERPROFILE%\\x");
        assert_eq!(hide("D:\\App Data\\Local\\Taser\\taser.log"), "%LOCALAPPDATA%\\Taser\\taser.log");
        assert_eq!(hide("D:\\APPDAT~1\\Local\\Taser"), "%LOCALAPPDATA%\\Taser");
        // Local app data inside the user's folder is hidden as part of it.
        let inside =
            known_folders(Some("C:\\Users\\pc".into()), Some("C:\\Users\\pc\\AppData\\Local".into()), |_| None);
        assert_eq!(inside, vec![("C:\\Users\\pc".to_string(), "%USERPROFILE%")]);
        // A short form that is the long one (any case) is not listed twice.
        let same = known_folders(Some("C:\\Users\\pc".into()), None, |_| Some("C:\\USERS\\PC".into()));
        assert_eq!(same.len(), 1);
        assert!(known_folders(None, Some("C:\\".into()), |_| None).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn short_paths_come_from_windows() {
        let temp = std::env::temp_dir();
        let short = short_path(&temp.to_string_lossy()).expect("the temp folder exists");
        // 8.3 names may be off on the volume; then the short form is the long one.
        assert!(std::path::Path::new(&short).is_dir(), "{short}");
        assert_eq!(short_path("Z:\\no\\such\\folder\\here"), None);
    }

    #[test]
    fn only_a_folder_below_a_root_counts_as_the_user_folder() {
        assert_eq!(below_root(Some("C:\\Users\\pc\\".into())).as_deref(), Some("C:\\Users\\pc"));
        assert_eq!(below_root(Some("C:\\".into())), None);
        assert_eq!(below_root(Some("\\\\server\\".into())), None);
        assert_eq!(below_root(Some(String::new())), None);
        assert_eq!(below_root(None), None);
    }

    #[test]
    fn odd_text_does_not_panic() {
        let pieces = [
            "é",
            "://",
            "data:",
            "C:\\Users\\Pc",
            "\"",
            ")",
            "(",
            " ",
            "\u{2028}",
            "\u{85}",
            "ğ",
            "x",
            "file:",
            ":",
            "\\",
            "/",
            ".",
            "ı",
            "\0",
            "\n",
            "<url>",
            "]",
        ];
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    let line = format!("{a}{b}{c}{a}");
                    let _ = format_line(&line, &pc());
                }
            }
        }
        // And longer mixes, from a fixed xorshift sequence.
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..20_000 {
            let mut line = String::new();
            for _ in 0..12 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                line.push_str(pieces[(x % pieces.len() as u64) as usize]);
            }
            let _ = format_line(&line, &pc());
        }
    }

    /// The folder the panicking child process logs to.
    const PANIC_CHILD_DIR: &str = "XB_TEST_PANIC_CHILD_DIR";
    /// The user folder (and local app data in it) the child processes are
    /// given: the test's own, not this machine's.
    const CHILD_HOME: &str = "C:\\Users\\zzsecretuser";
    const CHILD_LOCAL: &str = "C:\\Users\\zzsecretuser\\AppData\\Local";
    /// How the child panics: `text` (the default), `number`, `static`,
    /// `locked`, `poisoned` or `before-init`.
    const PANIC_CHILD_KIND: &str = "XB_TEST_PANIC_CHILD_KIND";
    /// A child that has not ended by then is taken as hung.
    const PANIC_CHILD_DEADLINE: std::time::Duration = std::time::Duration::from_secs(20);

    /// Run only by the panic tests below, as a child process (so the panic
    /// hook is never changed in the process running the other tests): it
    /// sets up the log as `main` does, then panics.
    #[test]
    #[ignore = "a child process of the panic tests below"]
    fn panicking_child() {
        let Some(dir) = std::env::var_os(PANIC_CHILD_DIR) else { return };
        let kind = std::env::var(PANIC_CHILD_KIND).unwrap_or_default();
        if kind != "before-init" {
            init(Some(Path::new(&dir)));
        }
        install_panic_hook();
        match kind.as_str() {
            "number" => std::panic::panic_any(7_u32),
            // No panic: `log!` itself, as every call site uses it.
            "logged" => {
                log!("could not open https://secret.example/page?q=zzsecretquery from {CHILD_HOME}\\AppData\\x.json")
            }
            // Rust's own slicing panics, which quote the string sliced.
            "boundary" => {
                let s = String::from("şifre: hidden words");
                let _ = &s[..std::hint::black_box(1)];
            }
            // The older wording, which quotes the string, through the hook.
            "quoting" => {
                panic!("byte index 1 is not a char boundary; it is inside 'ş' (bytes 0..2) of `{}`", "şifre hidden")
            }
            "bounds" => {
                let s = String::from("hidden `words`\nover two lines");
                let _ = &s[..std::hint::black_box(500)];
            }
            // A `&'static str` payload, not a `String`.
            "static" => panic!("child gave up"),
            // As if `log!` itself panicked: this thread holds the lock.
            "locked" => {
                let _held = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
                panic!("child gave up while logging");
            }
            "poisoned" => {
                let _ = std::panic::catch_unwind(|| {
                    let _held = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
                    panic!("first, under the lock");
                });
                panic!("second, after the lock was poisoned: {}", LOCK.is_poisoned());
            }
            _ => panic!("child gave up on {}", "https://secret.example/page"),
        }
    }

    /// What a panicking child left.
    struct Child {
        failed: bool,
        log: Option<String>,
        stderr: String,
    }

    impl Child {
        /// The log's lines after its "started" line.
        fn lines(&self) -> Vec<&str> {
            let log = self.log.as_deref().expect("the child wrote a log");
            let mut lines = log.lines();
            assert!(lines.next().is_some_and(|l| l.contains(" Taser ") && l.contains(" started (pid ")), "{log}");
            lines.collect()
        }
    }

    /// Runs `panicking_child` as `kind`; fails if it does not end in time.
    fn panic_in_a_child(name: &str, kind: &str) -> Child {
        let dir = temp_dir(name);
        let stderr_path = dir.join("stderr.txt");
        let stderr = std::fs::File::create(&stderr_path).expect("a file for the child's stderr");
        let exe = std::env::current_exe().expect("the test binary's path");
        let mut child = std::process::Command::new(exe)
            // `--nocapture`: else the test harness takes Rust's own panic
            // output, and it never reaches the child's stderr.
            .args(["log::tests::panicking_child", "--exact", "--ignored", "--test-threads=1", "--nocapture"])
            .env(PANIC_CHILD_DIR, &dir)
            .env(PANIC_CHILD_KIND, kind)
            // A user folder of the test's own, not this machine's: `init`
            // reads it before the first line.
            .env("USERPROFILE", CHILD_HOME)
            .env("LOCALAPPDATA", CHILD_LOCAL)
            .stdout(std::process::Stdio::null())
            .stderr(stderr)
            .spawn()
            .expect("the test binary starts again");
        let deadline = std::time::Instant::now() + PANIC_CHILD_DEADLINE;
        let status = loop {
            if let Some(status) = child.try_wait().expect("the child can be waited for") {
                break Some(status);
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let log = std::fs::read_to_string(dir.join(FILE_NAME)).ok();
        let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
        // Gone before any assertion can stop the test.
        let _ = std::fs::remove_dir_all(&dir);
        let status = status.unwrap_or_else(|| panic!("the {kind} child hung for {PANIC_CHILD_DEADLINE:?}"));
        Child { failed: !status.success(), log, stderr }
    }

    #[test]
    fn log_lines_are_redacted_in_the_file_and_on_stderr() {
        let child = panic_in_a_child("log-written", "logged");
        assert!(!child.failed, "{}", child.stderr);
        let lines = child.lines();
        let want = "could not open <url> from %USERPROFILE%\\AppData\\x.json";
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].ends_with(&format!("Z {want}")), "{lines:?}");
        assert!(child.stderr.contains(&format!("taser: {want}\n")), "{}", child.stderr);
        let file = child.log.as_deref().unwrap_or_default();
        for text in [file, child.stderr.as_str()] {
            assert!(!text.contains("secret.example") && !text.contains("zzsecret"), "{text}");
        }
    }

    #[test]
    fn a_panic_is_logged_before_the_process_ends() {
        let child = panic_in_a_child("log-panic-text", "text");
        assert!(child.failed);
        let panics = child.lines();
        assert_eq!(panics.len(), 1, "{panics:?}");
        let panic = panics[0];
        assert!(panic.contains(" panic at src") && panic.contains("log.rs:"), "{panic}");
        assert!(panic.contains(" in thread "), "{panic}");
        assert!(panic.ends_with(": child gave up on <url>"), "{panic}");
        assert!(!child.log.as_deref().unwrap_or_default().contains("secret"));
        // Rust's own hook still ran after ours, and printed to stderr.
        assert!(child.stderr.contains("panicked at"), "{}", child.stderr);
    }

    #[test]
    fn a_panic_without_a_text_message_says_so() {
        let child = panic_in_a_child("log-panic-number", "number");
        let panics = child.lines();
        assert_eq!(panics.len(), 1, "{panics:?}");
        assert!(panics[0].contains(" panic at src") && panics[0].ends_with(": (no message)"), "{panics:?}");
        let child = panic_in_a_child("log-panic-static", "static");
        let panics = child.lines();
        assert_eq!(panics.len(), 1, "{panics:?}");
        assert!(panics[0].ends_with(": child gave up"), "{panics:?}");
    }

    #[test]
    fn a_slicing_panic_logs_no_part_of_the_string() {
        // Newer toolchains no longer quote the string; older ones (and the
        // `rust-version` one, maybe) do. Either way none of it is logged,
        // and a quote, if any, reads `<text>`.
        for (name, kind, said) in [
            ("log-panic-boundary", "boundary", "is not a char boundary"),
            ("log-panic-bounds", "bounds", "out of bounds"),
        ] {
            let child = panic_in_a_child(name, kind);
            let panics = child.lines();
            assert_eq!(panics.len(), 1, "{panics:?}");
            assert!(panics[0].contains(said), "{panics:?}");
            assert!(!panics[0].contains("hidden") && !panics[0].contains("words"), "{panics:?}");
            assert!(!panics[0].contains('`') || panics[0].contains("`<text>`"), "{panics:?}");
        }
        let child = panic_in_a_child("log-panic-quoting", "quoting");
        let panics = child.lines();
        assert_eq!(panics.len(), 1, "{panics:?}");
        assert!(panics[0].ends_with("(bytes 0..2) of `<text>`"), "{panics:?}");
        assert!(!panics[0].contains("hidden"), "{panics:?}");
    }

    #[test]
    fn a_panic_while_the_log_is_locked_or_poisoned_is_still_logged() {
        let child = panic_in_a_child("log-panic-locked", "locked");
        assert!(child.failed);
        let panics = child.lines();
        assert_eq!(panics.len(), 1, "{panics:?}");
        assert!(panics[0].ends_with(": child gave up while logging"), "{panics:?}");
        let child = panic_in_a_child("log-panic-poisoned", "poisoned");
        assert!(child.failed);
        let panics = child.lines();
        assert_eq!(panics.len(), 2, "{panics:?}");
        assert!(panics[0].ends_with(": first, under the lock"), "{panics:?}");
        assert!(panics[1].ends_with(": second, after the lock was poisoned: true"), "{panics:?}");
    }

    #[test]
    fn a_panic_before_init_writes_no_file_and_does_not_hang() {
        let child = panic_in_a_child("log-panic-early", "before-init");
        assert!(child.failed);
        assert!(child.log.is_none());
        assert!(child.stderr.contains("panicked at"), "{}", child.stderr);
    }
}
