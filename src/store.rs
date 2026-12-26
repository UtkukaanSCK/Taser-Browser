//! Small versioned JSON files in the data folder (session.json, window.json;
//! later tasks add their own through the same `Stored` trait).
//!
//! - Every file is a JSON object carrying `"v": 1` next to the type's fields.
//! - Writes are atomic: a `.tmp` file is written and synced, then renamed over
//!   the real one (retried briefly). The first write of each run first copies
//!   the previous good file to `.bak`, best effort: a failed copy is logged
//!   and the save goes on.
//! - What was written is recorded only once the write succeeded, so a failed
//!   save is retried by the next one, even with the same content.
//! - A file that cannot be read (bad JSON, no or zero `"v"`, wrong shape, over
//!   the type's size limit) is renamed to `.corrupt`; then the `.bak` is
//!   tried, then the type's default. Nothing here panics.
//! - A file from a newer version (`"v"` above `VERSION`) is used as far as it
//!   parses, but never overwritten, so going back a version loses nothing.
//! - What is read back is untrusted: each type's `sanitize` bounds it.
//!
//! Writes go to one background thread (coalesced per file, identical bytes
//! skipped) so the UI thread never waits on the disk; `flush` waits for it,
//! with a time limit, before the app exits.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::Write;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::Duration;

/// The format version written into every file.
pub const VERSION: u64 = 1;

/// A type kept in its own file in the data folder.
pub trait Stored: Serialize + DeserializeOwned + Default {
    /// File name, e.g. `session.json`.
    const NAME: &'static str;
    /// Larger files are not read (treated as corrupt) and not written.
    const MAX_BYTES: u64;
    /// Brings a value read from disk within the type's limits.
    fn sanitize(&mut self);
}

/// The self-test's own folder (its log, pictures and profile):
/// `$XB_SELFTEST_DIR`, or `%TEMP%\taser-selftest` when that is unset,
/// as an absolute path.
#[cfg(feature = "selftest")]
pub fn selftest_dir() -> PathBuf {
    let base = std::env::var_os("XB_SELFTEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("taser-selftest"));
    std::path::absolute(&base).unwrap_or(base)
}

/// Where profile data lives: `%LOCALAPPDATA%\Taser`. Self-test builds use
/// `selftest_dir()\profile` instead (an own WebView2 profile, own files and
/// an own single-instance name), and never the real folder.
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(feature = "selftest")]
    {
        Some(selftest_dir().join("profile"))
    }
    #[cfg(not(feature = "selftest"))]
    {
        // Keep profile data out of the exe folder (which may be read-only).
        std::env::var_os("LOCALAPPDATA").map(|d| profile_in(Path::new(&d)))
    }
}

/// The browser was called X-Browser until 2026-11-23. A profile made then
/// stays where it is and keeps being used: extensions.json and WebView2's
/// own profile hold absolute paths into it, so moving it would break the
/// installed extensions. Only a machine without one gets `Taser`.
#[cfg_attr(feature = "selftest", allow(dead_code))]
fn profile_in(base: &Path) -> PathBuf {
    let new = base.join("Taser");
    let old = base.join("X-Browser");
    if !new.exists() && old.is_dir() { old } else { new }
}

/// Where a loaded value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    File,
    Backup,
    Default,
}

#[derive(Debug)]
pub struct Loaded<T> {
    pub value: T,
    pub source: Source,
}

/// `path` with `suffix` appended to the whole name (`a.json` -> `a.json.bak`).
pub fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Just the version of a stored file (the rest is ignored here).
#[derive(serde::Deserialize)]
struct Header {
    v: Option<u64>,
}

enum Read<T> {
    Ok {
        value: T,
        newer: bool,
    },
    Missing,
    /// Written by a newer version and not understood: left alone.
    NewerUnreadable,
    Bad(String),
}

fn read_file<T: Stored>(path: &Path) -> Read<T> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Read::Missing,
        Err(e) => return Read::Bad(e.to_string()),
    };
    if meta.len() > T::MAX_BYTES {
        return Read::Bad(format!("{} bytes, limit {}", meta.len(), T::MAX_BYTES));
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => return Read::Bad(e.to_string()),
    };
    // Only an object: serde would also map an array onto a struct.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Read::Bad("not a JSON object".into());
    }
    let version = match serde_json::from_slice::<Header>(&bytes) {
        Ok(Header { v: Some(v) }) if v >= 1 => v,
        Ok(_) => return Read::Bad("missing or invalid \"v\"".into()),
        Err(e) => return Read::Bad(json_error(&e)),
    };
    let newer = version > VERSION;
    match serde_json::from_slice::<T>(&bytes) {
        Ok(mut value) => {
            value.sanitize();
            Read::Ok { value, newer }
        }
        Err(_) if newer => Read::NewerUnreadable,
        Err(e) => Read::Bad(json_error(&e)),
    }
}

/// Why JSON could not be read, without quoting the file: serde_json's own
/// message can carry a value from it (a page title, say), which the log
/// must not.
fn json_error(e: &serde_json::Error) -> String {
    use serde_json::error::Category;
    let kind = match e.classify() {
        Category::Io => "read error",
        Category::Syntax => "not valid JSON",
        Category::Data => "unexpected value",
        Category::Eof => "cut short",
    };
    format!("{kind} at line {} column {}", e.line(), e.column())
}

/// Moves an unreadable file out of the way, keeping it for inspection.
fn set_aside(path: &Path, why: &str) {
    log!("{} is unreadable ({why}); moved to .corrupt", path.display());
    let _ = std::fs::rename(path, sibling(path, ".corrupt"));
}

/// Attempts at the final rename (a virus scanner or indexer may hold the
/// target open for a moment).
const RENAME_TRIES: u32 = 3;

/// Replaces `to` with `from` in one step (MoveFileEx with REPLACE_EXISTING),
/// retrying briefly.
fn rename_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 1;
    loop {
        match std::fs::rename(from, to) {
            Err(_) if tries < RENAME_TRIES => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// Writes `bytes` to `path` atomically. With `backup`, first copies the
/// current file (if any) to `.bak`, atomically too; that copy is best
/// effort and never stops the save itself.
pub fn write_atomic(path: &Path, bytes: &[u8], backup: bool) -> std::io::Result<()> {
    fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let mut f = std::fs::File::create(path)?;
        f.write_all(bytes)?;
        f.sync_all()
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if backup && let Ok(old) = std::fs::read(path) {
        let tmp = sibling(path, ".bak.tmp");
        if let Err(e) = write_synced(&tmp, &old).and_then(|()| rename_retry(&tmp, &sibling(path, ".bak"))) {
            log!("cannot back up {}: {e}; saving anyway", path.display());
            let _ = std::fs::remove_file(&tmp);
        }
    }
    let tmp = sibling(path, ".tmp");
    write_synced(&tmp, bytes)?;
    rename_retry(&tmp, path)
}

/// How long `wipe_with` waits for the saves queued before it.
const WIPE_WAIT: Duration = Duration::from_secs(2);

/// Deletes the copies a store keeps next to `path`: `.bak`, `.bak.tmp`, `.tmp`,
/// `.corrupt` and `.bak.corrupt`. A missing one is fine; one that cannot be
/// deleted is logged (not by name), the rest are still tried, and an error is
/// returned.
pub fn remove_copies(path: &Path) -> std::io::Result<()> {
    let mut result = Ok(());
    for suffix in [".bak", ".bak.tmp", ".tmp", ".corrupt", ".bak.corrupt"] {
        let copy = sibling(path, suffix);
        if let Err(e) = std::fs::remove_file(&copy)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log!(
                "cannot delete a copy of {}{suffix}: {e}",
                path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            );
            result = Err(e);
        }
    }
    result
}

/// Waits for one answer to "is it done, and on disk?", from whichever thread
/// has it. Dropped unanswered (the thread it was sent to is gone), it says no.
pub struct Answer(Option<Box<dyn FnOnce(bool) + Send>>);

impl Answer {
    pub fn new(told: impl FnOnce(bool) + Send + 'static) -> Self {
        Self(Some(Box::new(told)))
    }

    pub fn send(mut self, ok: bool) {
        if let Some(told) = self.0.take() {
            told(ok);
        }
    }

    /// `N` answers in place of this one: it is given when all of them are,
    /// yes only if every one was.
    pub fn split<const N: usize>(self) -> [Answer; N] {
        struct All {
            ok: AtomicBool,
            /// Behind a `Mutex` only to be `Sync`: taken by `drop` alone.
            then: Mutex<Option<Answer>>,
        }
        impl Drop for All {
            fn drop(&mut self) {
                if let Some(then) = self.then.get_mut().unwrap_or_else(PoisonError::into_inner).take() {
                    then.send(*self.ok.get_mut());
                }
            }
        }
        // The last share to go drops `All`; `Arc` orders that after the rest.
        let all = Arc::new(All { ok: AtomicBool::new(true), then: Mutex::new(Some(self)) });
        std::array::from_fn(|_| {
            let all = all.clone();
            Answer::new(move |ok| {
                all.ok.fetch_and(ok, Ordering::Relaxed);
            })
        })
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if let Some(told) = self.0.take() {
            told(false);
        }
    }
}

/// What is on disk, and what will be once the queued writes land.
#[derive(Default)]
struct Written {
    /// Bytes of the last successful write.
    last: Option<Vec<u8>>,
    /// Bytes of the last write handed out (queued or written), to skip
    /// identical ones; `last` again once that write has ended.
    queued: Option<Vec<u8>>,
    /// The number of the last write handed out: only its end says what
    /// `queued` should be, an older one may carry the same bytes.
    number: u64,
    /// The last write that ended did not reach the disk.
    failed: bool,
    /// Copy the file to `.bak` before the first successful write of this run
    /// (only when it was read back fine, so a good `.bak` is never replaced
    /// by junk).
    backup_pending: bool,
}

type Shared = std::sync::Arc<std::sync::Mutex<Written>>;

fn lock(state: &Shared) -> std::sync::MutexGuard<'_, Written> {
    state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Writes `bytes` (with the backup still pending, if any) and records it
/// only once it is on disk; a failed write is retried by the next save,
/// even with the same bytes.
fn write_tracked(path: &Path, number: u64, bytes: &[u8], state: &Shared) -> std::io::Result<()> {
    let backup = lock(state).backup_pending;
    let written = write_atomic(path, bytes, backup);
    let mut s = lock(state);
    s.failed = written.is_err();
    if written.is_ok() {
        s.last = Some(bytes.to_vec());
        s.backup_pending = false;
    }
    // Unless something newer is on its way, the next save compares against
    // what really is on disk.
    if s.number == number {
        s.queued = s.last.clone();
    }
    written
}

/// One stored file.
pub struct Store<T> {
    path: PathBuf,
    /// The file is from a newer version: never overwrite it.
    read_only: bool,
    /// Shared with the writer thread.
    written: Shared,
    _type: PhantomData<fn() -> T>,
}

#[derive(Serialize)]
struct Versioned<'a, T> {
    v: u64,
    #[serde(flatten)]
    data: &'a T,
}

impl<T: Stored> Store<T> {
    pub fn new(dir: &Path) -> Self {
        Self { path: dir.join(T::NAME), read_only: false, written: Shared::default(), _type: PhantomData }
    }

    #[cfg_attr(not(feature = "selftest"), allow(dead_code))]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the file, falling back to `.bak`, then to the default.
    pub fn load(&mut self) -> Loaded<T> {
        match read_file::<T>(&self.path) {
            Read::Ok { value, newer } => {
                self.read_only = newer;
                lock(&self.written).backup_pending = !newer;
                return Loaded { value, source: Source::File };
            }
            Read::NewerUnreadable => {
                self.read_only = true;
                return Loaded { value: T::default(), source: Source::Default };
            }
            Read::Bad(why) => set_aside(&self.path, &why),
            Read::Missing => {}
        }
        let bak = sibling(&self.path, ".bak");
        match read_file::<T>(&bak) {
            Read::Ok { value, newer } => {
                self.read_only = newer;
                Loaded { value, source: Source::Backup }
            }
            Read::NewerUnreadable => {
                self.read_only = true;
                Loaded { value: T::default(), source: Source::Default }
            }
            Read::Bad(why) => {
                set_aside(&bak, &why);
                Loaded { value: T::default(), source: Source::Default }
            }
            Read::Missing => Loaded { value: T::default(), source: Source::Default },
        }
    }

    /// Whether the last write did not reach the disk: what is there may be
    /// older than what was last saved, until a save succeeds.
    pub fn behind(&self) -> bool {
        lock(&self.written).failed
    }

    /// The bytes to write for `value` and the number of that write, or None
    /// when nothing should be written (read-only, unchanged, too large, not
    /// serializable).
    fn encode(&self, value: &T) -> Option<(u64, Vec<u8>)> {
        if self.read_only {
            return None;
        }
        let bytes = match serde_json::to_vec(&Versioned { v: VERSION, data: value }) {
            Ok(b) => b,
            Err(e) => {
                log!("cannot encode {}: {e}", T::NAME);
                return None;
            }
        };
        if bytes.len() as u64 > T::MAX_BYTES {
            log!("{} would be {} bytes; not written", T::NAME, bytes.len());
            return None;
        }
        // Against the last queued bytes, not the last written: reverting to
        // what is on disk while another value is still queued must be written.
        let mut s = lock(&self.written);
        if s.queued.as_ref() == Some(&bytes) {
            return None;
        }
        s.queued = Some(bytes.clone());
        s.number = s.number.wrapping_add(1);
        Some((s.number, bytes))
    }

    /// Saves `value` in the background (see `flush`).
    pub fn save(&mut self, value: &T) {
        let Some((number, bytes)) = self.encode(value) else { return };
        send_write(self.path.clone(), number, bytes, self.written.clone(), Vec::new());
    }

    /// `save`, then `done` with whether the file now holds `value` (or a
    /// newer one saved after it): for what must not be acted on unless a later
    /// start can know of it. Written even if the same bytes were already;
    /// `done` runs on the writer thread, or here when there is nothing to wait
    /// for.
    pub fn save_then(&mut self, value: &T, done: impl FnOnce(bool) + Send + 'static) {
        lock(&self.written).queued = None;
        let Some((number, bytes)) = self.encode(value) else { return done(false) };
        send_write(self.path.clone(), number, bytes, self.written.clone(), vec![Box::new(done)]);
    }

    /// Saves `value` right away on this thread.
    pub fn save_now(&mut self, value: &T) -> std::io::Result<()> {
        match self.encode(value) {
            Some((number, bytes)) => write_tracked(&self.path, number, &bytes, &self.written),
            None => Ok(()),
        }
    }

    /// Replaces the file with `value` (what a "clear" leaves) so that nothing
    /// of what was there stays on disk: the write is made right now on this
    /// thread, after the saves queued so far, with no `.bak` of the old file,
    /// and every copy the store keeps of it (`.bak`, `.bak.tmp`, `.tmp`,
    /// `.corrupt`, `.bak.corrupt`) is deleted. Saves after it make no `.bak`
    /// either until the next run has read the file. A file from a newer
    /// version is left alone, as for any save. An error: the file could not be
    /// written, or a copy of it could not be deleted.
    pub fn wipe_with(&mut self, value: &T) -> std::io::Result<()> {
        if self.read_only {
            return Ok(());
        }
        // A queued save must not land after this, nor copy the old file.
        flush(WIPE_WAIT);
        lock(&self.written).backup_pending = false;
        let written = match self.encode(value) {
            Some((number, bytes)) => write_tracked(&self.path, number, &bytes, &self.written),
            None => Ok(()),
        };
        let removed = remove_copies(&self.path);
        written.and(removed)
    }
}

/// Who is told whether a write landed (`save_then`).
type Done = Box<dyn FnOnce(bool) + Send>;

/// One write on its way to the disk.
struct Queued {
    path: PathBuf,
    number: u64,
    bytes: Vec<u8>,
    state: Shared,
    done: Vec<Done>,
}

impl Queued {
    fn run(self) {
        let written = write_tracked(&self.path, self.number, &self.bytes, &self.state);
        if let Err(e) = &written {
            log!("cannot write {}: {e}", self.path.display());
        }
        for done in self.done {
            done(written.is_ok());
        }
    }
}

/// Hands a write to the writer thread, or makes it here if there is none.
fn send_write(path: PathBuf, number: u64, bytes: Vec<u8>, state: Shared, done: Vec<Done>) {
    let write = Queued { path, number, bytes, state, done };
    match writer() {
        Some(tx) => {
            if let Err(mpsc::SendError(Msg::Write(write))) = tx.send(Msg::Write(write)) {
                write.run();
            }
        }
        None => write.run(),
    }
}

enum Msg {
    Write(Queued),
    Flush(mpsc::Sender<()>),
}

/// The background writer, started on first use (None if no thread could be
/// started; then writes happen on the caller's thread).
fn writer() -> Option<&'static mpsc::Sender<Msg>> {
    static TX: OnceLock<Option<mpsc::Sender<Msg>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("xb-store".into()).spawn(move || run_writer(rx)).ok().map(|_| tx)
    })
    .as_ref()
}

fn run_writer(rx: mpsc::Receiver<Msg>) {
    while let Ok(first) = rx.recv() {
        // Everything queued meanwhile: only the newest bytes per file count.
        let mut writes: Vec<Queued> = Vec::new();
        let mut flushes = Vec::new();
        for msg in std::iter::once(first).chain(rx.try_iter()) {
            match msg {
                Msg::Write(mut write) => match writes.iter_mut().find(|w| w.path == write.path) {
                    // Who waits for the older bytes is told of the newer ones.
                    Some(older) => {
                        write.done.append(&mut older.done);
                        *older = write;
                    }
                    None => writes.push(write),
                },
                Msg::Flush(done) => flushes.push(done),
            }
        }
        for write in writes {
            write.run();
        }
        for done in flushes {
            let _ = done.send(());
        }
    }
}

/// Waits (at most `timeout`) until every save queued so far is on disk.
/// False on timeout.
pub fn flush(timeout: Duration) -> bool {
    let Some(tx) = writer() else { return true };
    let (done_tx, done_rx) = mpsc::channel();
    if tx.send(Msg::Flush(done_tx)).is_err() {
        return false;
    }
    done_rx.recv_timeout(timeout).is_ok()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde::Deserialize;

    /// A fresh, empty folder under the system temp dir.
    pub fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xb-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn profile_keeps_an_old_x_browser_folder() {
        let base = temp_dir("profile-name");
        assert_eq!(profile_in(&base), base.join("Taser"));
        std::fs::create_dir(base.join("X-Browser")).unwrap();
        assert_eq!(profile_in(&base), base.join("X-Browser"));
        std::fs::create_dir(base.join("Taser")).unwrap();
        assert_eq!(profile_in(&base), base.join("Taser"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
    #[serde(default)]
    struct Demo {
        items: Vec<String>,
    }

    impl Stored for Demo {
        const NAME: &'static str = "demo.json";
        const MAX_BYTES: u64 = 256;
        fn sanitize(&mut self) {
            self.items.retain(|s| s.len() <= 8);
            self.items.truncate(3);
        }
    }

    fn demo(items: &[&str]) -> Demo {
        Demo { items: items.iter().map(|s| s.to_string()).collect() }
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn json_errors_do_not_quote_the_file() {
        let e = serde_json::from_str::<Demo>(r#"{"v":1,"items":"My bank statement"}"#).unwrap_err();
        assert!(e.to_string().contains("My bank statement"), "{e}");
        assert_eq!(json_error(&e), "unexpected value at line 1 column 34");
        let e = serde_json::from_str::<Demo>(r#"{"v":1,"items":["a""#).unwrap_err();
        assert_eq!(json_error(&e), "cut short at line 1 column 19");
    }

    #[test]
    fn unreadable_files_are_not_quoted_in_the_log() {
        let dir = temp_dir("bad-quoted");
        let path = dir.join(Demo::NAME);
        for (text, expected) in [
            // Fails at the first parse, of `"v"` alone.
            (r#"{"v":"My bank"}"#, "unexpected value at line 1 column 14"),
            // Fails at the second, of the whole type.
            (r#"{"v":1,"items":"My bank"}"#, "unexpected value at line 1 column 24"),
            (r#"{"v":1,"items":["My bank"#, "cut short at line 1 column 24"),
            (r#"{"v":1,"items":[}"#, "not valid JSON at line 1 column 17"),
        ] {
            std::fs::write(&path, text).unwrap();
            match read_file::<Demo>(&path) {
                Read::Bad(why) => {
                    assert!(!why.contains("My bank"), "{why}");
                    assert_eq!(why, expected, "{text}");
                }
                _ => panic!("{text} read as good"),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_atomically_with_version_and_backup() {
        let dir = temp_dir("atomic");
        let mut s = Store::<Demo>::new(&dir);
        assert_eq!(s.load().source, Source::Default);
        s.save_now(&demo(&["a"])).unwrap();
        assert_eq!(read(&dir.join("demo.json")), r#"{"v":1,"items":["a"]}"#);
        assert!(!dir.join("demo.json.tmp").exists());
        // No good file was read this run: no .bak yet.
        assert!(!dir.join("demo.json.bak").exists());

        // Next run: the first write keeps the previous good file as .bak,
        // later writes of that run leave the .bak alone.
        let mut s = Store::<Demo>::new(&dir);
        let l = s.load();
        assert_eq!((l.source, l.value), (Source::File, demo(&["a"])));
        s.save_now(&demo(&["b"])).unwrap();
        s.save_now(&demo(&["c"])).unwrap();
        assert_eq!(read(&dir.join("demo.json")), r#"{"v":1,"items":["c"]}"#);
        assert_eq!(read(&dir.join("demo.json.bak")), r#"{"v":1,"items":["a"]}"#);
        assert!(!dir.join("demo.json.tmp").exists() && !dir.join("demo.json.bak.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_wipe_leaves_no_copy_of_what_it_replaced() {
        let dir = temp_dir("wipe");
        let file = dir.join("demo.json");
        std::fs::write(&file, r#"{"v":1,"items":["old"]}"#).unwrap();
        for suffix in [".bak.tmp", ".corrupt", ".bak.corrupt", ".tmp"] {
            std::fs::write(dir.join(format!("demo.json{suffix}")), "old").unwrap();
        }
        let mut s = Store::<Demo>::new(&dir);
        assert_eq!(s.load().value, demo(&["old"]));
        // The first save of a run keeps the old file as .bak: what a wipe must undo.
        s.save_now(&demo(&["a"])).unwrap();
        assert_eq!(read(&dir.join("demo.json.bak")), r#"{"v":1,"items":["old"]}"#);
        s.wipe_with(&demo(&[])).unwrap();
        assert_eq!(read(&file), r#"{"v":1,"items":[]}"#);
        for suffix in [".bak", ".bak.tmp", ".tmp", ".corrupt", ".bak.corrupt"] {
            assert!(!dir.join(format!("demo.json{suffix}")).exists(), "{suffix} is gone");
        }
        // A save after it makes no .bak (of the emptied file, nor of anything).
        s.save_now(&demo(&["b"])).unwrap();
        assert!(!dir.join("demo.json.bak").exists());
        // A wipe as the first write of a run: the old file is not copied either.
        let mut again = Store::<Demo>::new(&dir);
        again.load();
        again.wipe_with(&demo(&[])).unwrap();
        assert_eq!(read(&file), r#"{"v":1,"items":[]}"#);
        assert!(!dir.join("demo.json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_split_answer_is_yes_only_if_every_part_was() {
        for (parts, want) in
            [([Some(true), Some(true)], true), ([Some(false), Some(true)], false), ([Some(true), None], false)]
        {
            let (tx, rx) = mpsc::channel();
            let shares: [Answer; 2] = Answer::new(move |ok| tx.send(ok).unwrap()).split();
            for (share, said) in shares.into_iter().zip(parts) {
                assert!(rx.try_recv().is_err(), "not before the last part");
                match said {
                    Some(ok) => share.send(ok),
                    None => drop(share),
                }
            }
            assert_eq!(rx.try_recv(), Ok(want), "{parts:?}");
        }
    }

    #[test]
    fn a_wipe_leaves_a_newer_versions_file_alone() {
        let dir = temp_dir("wipe-newer");
        let file = dir.join("demo.json");
        std::fs::write(&file, r#"{"v":2,"items":["new"]}"#).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        s.load();
        s.wipe_with(&demo(&[])).unwrap();
        assert_eq!(read(&file), r#"{"v":2,"items":["new"]}"#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_that_is_waited_for_says_whether_it_landed() {
        let dir = temp_dir("save-then");
        let mut s = Store::<Demo>::new(&dir);
        let ask = |s: &mut Store<Demo>, value: &Demo| {
            let (tx, rx) = mpsc::channel();
            s.save_then(value, move |ok| {
                let _ = tx.send(ok);
            });
            rx.recv_timeout(Duration::from_secs(10))
        };
        assert_eq!(ask(&mut s, &demo(&["a"])), Ok(true));
        // The same bytes again are written again: the answer is about the disk.
        std::fs::remove_file(dir.join("demo.json")).unwrap();
        assert_eq!(ask(&mut s, &demo(&["a"])), Ok(true));
        assert!(dir.join("demo.json").exists());
        // A folder in the file's place: the write fails and says so.
        std::fs::remove_file(dir.join("demo.json")).unwrap();
        std::fs::create_dir(dir.join("demo.json")).unwrap();
        assert_eq!(ask(&mut s, &demo(&["b"])), Ok(false));
        // A newer version's file is never written, and that is a no.
        std::fs::remove_dir(dir.join("demo.json")).unwrap();
        std::fs::write(dir.join("demo.json"), r#"{"v":2,"items":["new"]}"#).unwrap();
        let mut newer = Store::<Demo>::new(&dir);
        newer.load();
        assert_eq!(ask(&mut newer, &demo(&["c"])), Ok(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn identical_saves_are_skipped() {
        let dir = temp_dir("same");
        let mut s = Store::<Demo>::new(&dir);
        s.save_now(&demo(&["a"])).unwrap();
        std::fs::remove_file(dir.join("demo.json")).unwrap();
        s.save_now(&demo(&["a"])).unwrap();
        assert!(!dir.join("demo.json").exists(), "same bytes are not written twice");
        s.save_now(&demo(&["b"])).unwrap();
        assert!(dir.join("demo.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_moves_aside_then_backup_then_default() {
        let dir = temp_dir("corrupt");
        let file = dir.join("demo.json");
        std::fs::write(&file, b"{not json").unwrap();
        std::fs::write(dir.join("demo.json.bak"), br#"{"v":1,"items":["old"]}"#).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        let l = s.load();
        assert_eq!((l.source, l.value), (Source::Backup, demo(&["old"])));
        assert!(!file.exists());
        assert_eq!(read(&dir.join("demo.json.corrupt")), "{not json");
        // Loaded from .bak: the first save must not replace the good .bak.
        s.save_now(&demo(&["new"])).unwrap();
        assert_eq!(read(&dir.join("demo.json.bak")), r#"{"v":1,"items":["old"]}"#);

        // Both bad: default, both set aside.
        std::fs::write(&file, b"[]").unwrap();
        std::fs::write(dir.join("demo.json.bak"), b"").unwrap();
        let l = Store::<Demo>::new(&dir).load();
        assert_eq!((l.source, l.value), (Source::Default, Demo::default()));
        assert!(dir.join("demo.json.bak.corrupt").exists());
        assert!(!file.exists() && !dir.join("demo.json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversize_and_wrongly_shaped_files_are_corrupt() {
        let dir = temp_dir("shape");
        let file = dir.join("demo.json");
        let big = format!(r#"{{"v":1,"items":["{}"]}}"#, "x".repeat(300));
        for bad in [big.as_str(), r#"{"v":1,"items":"nope"}"#, r#"{"v":1,"items":[1]}"#, "null"] {
            std::fs::write(&file, bad).unwrap();
            let l = Store::<Demo>::new(&dir).load();
            assert_eq!(l.source, Source::Default, "{bad}");
            assert!(!file.exists() && dir.join("demo.json.corrupt").exists(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_must_be_present_and_newer_files_are_kept() {
        let dir = temp_dir("version");
        let file = dir.join("demo.json");
        for bad in [r#"{"items":["a"]}"#, r#"{"v":0,"items":["a"]}"#, r#"{"v":"1","items":["a"]}"#] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(Store::<Demo>::new(&dir).load().source, Source::Default, "{bad}");
            assert!(!file.exists(), "{bad}");
        }
        std::fs::remove_file(dir.join("demo.json.corrupt")).unwrap();
        // A newer file is read (unknown fields ignored) but never rewritten.
        let newer = r#"{"v":2,"items":["a"],"extra":true}"#;
        std::fs::write(&file, newer).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        let l = s.load();
        assert_eq!((l.source, l.value), (Source::File, demo(&["a"])));
        s.save_now(&demo(&["b"])).unwrap();
        assert_eq!(read(&file), newer);
        // ... also when it does not parse as this version's shape.
        let newer = r#"{"v":3,"items":{"changed":1}}"#;
        std::fs::write(&file, newer).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        assert_eq!(s.load().source, Source::Default);
        s.save_now(&demo(&["b"])).unwrap();
        assert_eq!(read(&file), newer);
        assert!(!dir.join("demo.json.corrupt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_back_data_is_sanitized_and_oversize_writes_refused() {
        let dir = temp_dir("sanitize");
        std::fs::write(dir.join("demo.json"), r#"{"v":1,"items":["ok","much-too-long","b","c","d"]}"#).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        assert_eq!(s.load().value, demo(&["ok", "b", "c"]));
        let huge = Demo { items: vec!["y".repeat(300)] };
        s.save_now(&huge).unwrap();
        assert!(read(&dir.join("demo.json")).contains("much-too-long"), "over MAX_BYTES: not written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_is_retried_by_an_identical_one() {
        let dir = temp_dir("retry");
        let file = dir.join("demo.json");
        // A folder where the temp file goes makes the write fail.
        std::fs::create_dir(dir.join("demo.json.tmp")).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        assert!(s.save_now(&demo(&["a"])).is_err());
        assert!(!file.exists());
        std::fs::remove_dir(dir.join("demo.json.tmp")).unwrap();
        s.save_now(&demo(&["a"])).unwrap();
        assert_eq!(read(&file), r#"{"v":1,"items":["a"]}"#, "same bytes, but the first try never landed");

        // The same through the background writer.
        std::fs::create_dir(dir.join("demo.json.tmp")).unwrap();
        s.save(&demo(&["b"]));
        assert!(flush(Duration::from_secs(5)));
        assert_eq!(read(&file), r#"{"v":1,"items":["a"]}"#);
        std::fs::remove_dir(dir.join("demo.json.tmp")).unwrap();
        s.save(&demo(&["b"]));
        assert!(flush(Duration::from_secs(5)));
        assert_eq!(read(&file), r#"{"v":1,"items":["b"]}"#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the writer meets when it coalesces: a write that fails while a
    /// newer one with the same bytes is still to come.
    #[test]
    fn a_write_that_lands_after_an_identical_one_failed_is_known_to_be_on_disk() {
        let dir = temp_dir("same-after-failure");
        let file = dir.join("demo.json");
        let mut s = Store::<Demo>::new(&dir);
        s.save_now(&demo(&["old"])).unwrap();
        let first = s.encode(&demo(&["new"])).unwrap();
        s.encode(&demo(&["between"])).unwrap();
        let newest = s.encode(&demo(&["new"])).unwrap();
        std::fs::create_dir(dir.join("demo.json.tmp")).unwrap();
        assert!(write_tracked(&file, first.0, &first.1, &s.written).is_err());
        assert!(s.behind());
        std::fs::remove_dir(dir.join("demo.json.tmp")).unwrap();
        write_tracked(&file, newest.0, &newest.1, &s.written).unwrap();
        assert!(!s.behind());
        // Back to the old value: the file holds the new one, so it is written.
        s.save_now(&demo(&["old"])).unwrap();
        assert_eq!(read(&file), r#"{"v":1,"items":["old"]}"#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_backup_stays_pending_until_a_save_lands() {
        let dir = temp_dir("pending");
        std::fs::write(dir.join("demo.json"), r#"{"v":1,"items":["old"]}"#).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        assert_eq!(s.load().source, Source::File);
        std::fs::create_dir(dir.join("demo.json.tmp")).unwrap();
        assert!(s.save_now(&demo(&["new"])).is_err());
        std::fs::remove_file(dir.join("demo.json.bak")).unwrap();
        std::fs::remove_dir(dir.join("demo.json.tmp")).unwrap();
        s.save_now(&demo(&["new"])).unwrap();
        assert_eq!(read(&dir.join("demo.json.bak")), r#"{"v":1,"items":["old"]}"#);
        assert_eq!(read(&dir.join("demo.json")), r#"{"v":1,"items":["new"]}"#);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_backup_never_stops_the_save() {
        let dir = temp_dir("bakfail");
        std::fs::write(dir.join("demo.json"), r#"{"v":1,"items":["old"]}"#).unwrap();
        let mut s = Store::<Demo>::new(&dir);
        assert_eq!(s.load().source, Source::File);
        std::fs::create_dir(dir.join("demo.json.bak.tmp")).unwrap();
        s.save_now(&demo(&["new"])).unwrap();
        assert_eq!(read(&dir.join("demo.json")), r#"{"v":1,"items":["new"]}"#);
        assert!(!dir.join("demo.json.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reverting_while_a_change_is_queued_is_written() {
        let dir = temp_dir("revert");
        let mut store = Store::<Demo>::new(&dir);
        let x = Demo { items: vec!["x".into()] };
        let a = Demo { items: vec!["a".into()] };
        store.save_now(&x).unwrap();
        // A is handed to the writer but has not landed yet.
        let (a_number, queued_a) = store.encode(&a).expect("A differs from X");
        // Back to X: not on disk once A lands, so it must be written too.
        let (x_number, back_to_x) = store.encode(&x).expect("X differs from the queued A");
        write_tracked(&store.path, a_number, &queued_a, &store.written).unwrap();
        write_tracked(&store.path, x_number, &back_to_x, &store.written).unwrap();
        assert_eq!(store.load().value.items, ["x"]);
        assert!(store.encode(&x).is_none(), "X again: already queued and written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn arrays_are_not_objects() {
        let dir = temp_dir("array");
        std::fs::write(dir.join("demo.json"), r#"[1,["a"]]"#).unwrap();
        assert_eq!(Store::<Demo>::new(&dir).load().source, Source::Default);
        assert!(dir.join("demo.json.corrupt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_saves_land_after_flush() {
        let dir = temp_dir("background");
        let mut s = Store::<Demo>::new(&dir);
        for i in 0..20 {
            s.save(&demo(&[&i.to_string()]));
        }
        assert!(flush(Duration::from_secs(5)));
        assert_eq!(read(&dir.join("demo.json")), r#"{"v":1,"items":["19"]}"#);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
