//! The browsing history of a Chromium browser (Chrome, Edge, Brave), read
//! from the SQLite file `History` in its profile folder.
//!
//! - The browser's files are only read. `History` and its `-wal` / `-journal`
//!   are copied into a new folder under `scratch`, which is deleted before
//!   `read` returns, and SQLite only ever opens the copy.
//! - The copy is untrusted: sizes (also the one a journal would give it back),
//!   rows, text, SQLite's own limits and the time a query may take are all
//!   bounded. Schema code is not trusted: no views, virtual tables or
//!   generated columns.
//! - Links are not followed, and the folder the copy goes in must not be one.
//! - `stop` ends a read at once, the copy removed: the user cleared the
//!   history, or Taser is closing.
//! - SQLite is Windows' own `winsqlite3.dll`, loaded from System32 only and
//!   only when something is imported.
//!
//! `read` does file work and may sleep briefly: never call it on the UI thread.

use std::path::Path;
use std::sync::atomic::AtomicBool;

/// One address of the other browser's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// http(s), without user name or password.
    pub url: String,
    pub title: String,
    /// Unix seconds of the latest visit.
    pub ts: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The profile has no `History` file.
    Missing,
    /// Another program keeps the file from being read.
    Locked,
    /// A file is over the size cap.
    TooBig,
    /// Not a readable history database, or the copy could not be made.
    Bad,
    /// `stop` was set.
    Stopped,
}

/// The newest `limit` addresses of the history in `profile`, newest first.
/// Hidden rows and anything that is not a web address are left out. Fewer
/// than the history holds may come back: the text of all rows together is
/// capped too.
#[cfg(windows)]
pub fn read(profile: &Path, scratch: &Path, limit: usize, stop: &AtomicBool) -> Result<Vec<Row>, Error> {
    let got = imp::read_with(profile, scratch, limit, &imp::CAPS, stop);
    // Whatever stopping broke, and a read that ended just before it.
    if stop.load(std::sync::atomic::Ordering::Relaxed) { Err(Error::Stopped) } else { got }
}

/// Writes a database for the self-test's made-up profile.
#[cfg(all(windows, feature = "selftest"))]
pub fn write_fixture(path: &Path, sql: &std::ffi::CStr) -> Result<(), Error> {
    let stop = AtomicBool::new(false);
    let until = imp::Until { at: std::time::Instant::now() + std::time::Duration::from_secs(5), stop: &stop };
    imp::Db::open(path, imp::OPEN_READWRITE | imp::OPEN_CREATE, &until)?.exec(sql)
}

/// Other systems have no `winsqlite3.dll`: there is nothing to import.
#[cfg(not(windows))]
pub fn read(_profile: &Path, _scratch: &Path, _limit: usize, _stop: &AtomicBool) -> Result<Vec<Row>, Error> {
    Err(Error::Missing)
}

#[cfg(windows)]
mod imp {
    use super::{Error, Row};
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::fs::{self, File, OpenOptions};
    use std::io::{self, Read, Seek, SeekFrom};
    use std::marker::PhantomData;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use windows::Win32::Foundation::{ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION};
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    use windows::core::{PCSTR, w};

    pub(super) struct Caps {
        /// Bytes of `History`.
        pub db: u64,
        /// Bytes of `-wal`, and of `-journal`.
        pub side: u64,
        /// Time SQLite gets for everything it runs.
        pub time: Duration,
    }

    pub(super) const CAPS: Caps = Caps { db: 512 << 20, side: 256 << 20, time: Duration::from_secs(30) };

    /// A longer title (in bytes) is not loaded: the row has no title.
    const MAX_TITLE_BYTES: i64 = 64 << 10;
    /// The largest page SQLite has.
    const MAX_PAGE_BYTES: u32 = 65_536;
    /// Bytes of addresses and titles returned, all rows together.
    const MAX_TEXT_BYTES: usize = 32 << 20;
    /// 1601-01-01 (WebKit's epoch) to 1970-01-01 in microseconds.
    pub(super) const WEBKIT_UNIX_MICROS: i64 = 11_644_473_600_000_000;
    /// How a rollback journal that names a super-journal ends.
    pub(super) const JOURNAL_MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];

    const SQLITE_OK: c_int = 0;
    const SQLITE_ROW: c_int = 100;
    const SQLITE_DONE: c_int = 101;
    const SQLITE_INTEGER: c_int = 1;
    const SQLITE_TEXT: c_int = 3;
    pub(super) const OPEN_READWRITE: c_int = 0x0000_0002;
    #[cfg(any(test, feature = "selftest"))]
    pub(super) const OPEN_CREATE: c_int = 0x0000_0004;
    const OPEN_NOMUTEX: c_int = 0x0000_8000;
    const OPEN_PRIVATECACHE: c_int = 0x0004_0000;

    /// `sqlite3_db_config` options and the value each is set to: no triggers,
    /// defensive mode, no views, and no trust in what the schema calls.
    const DB_CONFIG: [(c_int, c_int); 4] = [(1003, 0), (1010, 1), (1015, 0), (1017, 0)];

    /// `sqlite3_limit` categories and their values.
    const LIMITS: [(c_int, c_int); 12] = [
        (0, 8 << 20), // bytes in one string, blob or row
        (1, 100_000), // bytes of one SQL statement, the schema's included
        (2, 500),     // columns
        (3, 100),     // expression depth
        (4, 4),       // parts of a compound SELECT
        (5, 100_000), // instructions of one program
        (6, 8),       // function arguments
        (7, 0),       // attached databases
        (8, 100),     // bytes of a LIKE pattern
        (9, 8),       // bound parameters
        (10, 1),      // trigger depth
        (11, 0),      // worker threads
    ];

    type Progress = unsafe extern "system" fn(*mut c_void) -> c_int;

    /// An export of `module`, or `None` if this Windows' SQLite has none.
    macro_rules! symbol {
        ($module:expr, $name:ident, $signature:ty) => {{
            let name = concat!("sqlite3_", stringify!($name), "\0");
            // SAFETY: `module` is loaded and `name` is terminated.
            unsafe { GetProcAddress($module, PCSTR(name.as_ptr())) }.map(|symbol| {
                // SAFETY: the export of this name has this signature and
                // calling convention in `winsqlite3.h`.
                unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $signature>(symbol) }
            })
        }};
    }

    macro_rules! sqlite_api {
        (
            required { $($name:ident: $signature:ty,)+ }
            optional { $($extra:ident: $extra_signature:ty,)+ }
        ) => {
            /// The `sqlite3_*` functions used here.
            #[derive(Clone, Copy)]
            pub(super) struct Api {
                $($name: $signature,)+
                $($extra: Option<$extra_signature>,)+
            }

            fn load() -> Option<Api> {
                // SAFETY: a constant, terminated name, searched in System32
                // only. The module is never freed, so the pointers taken from
                // it stay valid as long as the process.
                let module = unsafe { LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
                Some(Api {
                    $($name: symbol!(module, $name, $signature)?,)+
                    $($extra: symbol!(module, $extra, $extra_signature),)+
                })
            }
        };
    }

    // `SQLITE_APICALL` is `__stdcall` ("system"); the variadic `db_config` is
    // `__cdecl` ("C").
    sqlite_api! {
        required {
            open_v2: unsafe extern "system" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int,
            close_v2: unsafe extern "system" fn(*mut c_void) -> c_int,
            db_config: unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int,
            limit: unsafe extern "system" fn(*mut c_void, c_int, c_int) -> c_int,
            progress_handler: unsafe extern "system" fn(*mut c_void, c_int, Option<Progress>, *mut c_void),
            exec: unsafe extern "system" fn(*mut c_void, *const c_char, *const c_void, *mut c_void, *mut *mut c_char) -> c_int,
            prepare_v2: unsafe extern "system" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int,
            bind_int64: unsafe extern "system" fn(*mut c_void, c_int, i64) -> c_int,
            step: unsafe extern "system" fn(*mut c_void) -> c_int,
            finalize: unsafe extern "system" fn(*mut c_void) -> c_int,
            column_type: unsafe extern "system" fn(*mut c_void, c_int) -> c_int,
            column_int64: unsafe extern "system" fn(*mut c_void, c_int) -> i64,
            column_text: unsafe extern "system" fn(*mut c_void, c_int) -> *const u8,
            column_bytes: unsafe extern "system" fn(*mut c_void, c_int) -> c_int,
        }
        optional {
            // SQLite 3.30.
            drop_modules: unsafe extern "system" fn(*mut c_void, *const *const c_char) -> c_int,
        }
    }

    pub(super) fn api() -> Result<Api, Error> {
        static API: OnceLock<Option<Api>> = OnceLock::new();
        (*API.get_or_init(load)).ok_or(Error::Bad)
    }

    /// When SQLite must give up: at `at`, or once `stop` is set.
    pub(super) struct Until<'stop> {
        pub at: Instant,
        pub stop: &'stop AtomicBool,
    }

    /// Stops a statement once its `Until` says so.
    unsafe extern "system" fn past_deadline(until: *mut c_void) -> c_int {
        // SAFETY: `Db::open` passes a pointer to an `Until` that the
        // connection's lifetime parameter keeps alive, with the flag it
        // borrows, as long as the connection; both are only read.
        let until = unsafe { &*until.cast::<Until<'_>>() };
        c_int::from(until.stop.load(Ordering::Relaxed) || Instant::now() >= until.at)
    }

    /// One connection, used by the thread that opened it.
    pub(super) struct Db<'until> {
        api: Api,
        handle: *mut c_void,
        until: PhantomData<&'until AtomicBool>,
    }

    impl<'until> Db<'until> {
        pub(super) fn open(path: &Path, flags: c_int, until: &'until Until<'_>) -> Result<Self, Error> {
            let api = api()?;
            let name = CString::new(path.to_str().ok_or(Error::Bad)?).map_err(|_| Error::Bad)?;
            let mut handle = ptr::null_mut();
            let flags = flags | OPEN_NOMUTEX | OPEN_PRIVATECACHE;
            // SAFETY: `name` is terminated and outlives the call, `handle` is
            // a place for the result, and no VFS name is given.
            let code = unsafe { (api.open_v2)(name.as_ptr(), &mut handle, flags, ptr::null()) };
            // Owned before the check: a failed open leaves a handle to close.
            let db = Db { api, handle, until: PhantomData };
            if code != SQLITE_OK || db.handle.is_null() {
                return Err(Error::Bad);
            }
            for (option, value) in DB_CONFIG {
                // SAFETY: these options take an `int` and an `int *` that may
                // be null. An older SQLite that lacks one only returns an
                // error: what it guards against is also covered by the table
                // check and by running nothing but `SELECT`.
                unsafe { (api.db_config)(db.handle, option, value, ptr::null_mut::<c_int>()) };
            }
            for (category, value) in LIMITS {
                // SAFETY: `handle` is open.
                unsafe { (api.limit)(db.handle, category, value) };
            }
            let argument = ptr::from_ref(until).cast_mut().cast::<c_void>();
            // SAFETY: `handle` is open, and `argument` is only read, for as
            // long as `'until`, which this connection cannot outlive.
            unsafe { (api.progress_handler)(db.handle, 1000, Some(past_deadline), argument) };
            Ok(db)
        }

        /// Set on the connection that reads the copy, not on one that writes a
        /// made-up database.
        pub(super) fn harden_for_reading(&self) {
            if let Some(drop_modules) = self.api.drop_modules {
                // No virtual table can be used, whatever the schema says of
                // it: every module goes, as none is asked to be kept.
                // SAFETY: `handle` is open and a null list is allowed.
                unsafe { drop_modules(self.handle, ptr::null()) };
            }
            // Closing must not copy a write-ahead log into the database: the
            // log says how long the database then is (`NO_CKPT_ON_CLOSE`).
            // SAFETY: as for `DB_CONFIG` in `open`.
            unsafe { (self.api.db_config)(self.handle, 1006, 1 as c_int, ptr::null_mut::<c_int>()) };
        }

        /// Lets a test write a schema that SQLite itself would not.
        #[cfg(test)]
        pub(super) fn allow_schema_edits(&self) {
            // SAFETY: as for `DB_CONFIG` in `open`.
            unsafe { (self.api.db_config)(self.handle, 1010, 0 as c_int, ptr::null_mut::<c_int>()) };
        }

        /// Lifts the length limit, to write what `read` must refuse.
        #[cfg(test)]
        pub(super) fn allow_long_values(&self) {
            // SAFETY: `handle` is open.
            unsafe { (self.api.limit)(self.handle, 0, 64 << 20) };
        }

        /// Runs statements whose rows are not wanted.
        pub(super) fn exec(&self, sql: &CStr) -> Result<(), Error> {
            // SAFETY: `handle` is open, `sql` is terminated, and there is no
            // callback and no place for a message to be allocated into.
            let code =
                unsafe { (self.api.exec)(self.handle, sql.as_ptr(), ptr::null(), ptr::null_mut(), ptr::null_mut()) };
            if code == SQLITE_OK { Ok(()) } else { Err(Error::Bad) }
        }

        fn prepare(&self, sql: &CStr) -> Result<Statement<'_>, Error> {
            let mut raw = ptr::null_mut();
            // SAFETY: `handle` is open, `sql` is terminated (length -1), `raw`
            // is a place for the result and the tail is not asked for.
            let code = unsafe { (self.api.prepare_v2)(self.handle, sql.as_ptr(), -1, &mut raw, ptr::null_mut()) };
            let statement = Statement { api: self.api, raw, db: PhantomData };
            if code == SQLITE_OK && !statement.raw.is_null() { Ok(statement) } else { Err(Error::Bad) }
        }
    }

    impl Drop for Db<'_> {
        fn drop(&mut self) {
            // SAFETY: the handle came from `open_v2` (or is null, which is
            // allowed), every statement borrowed `self` and is gone, and it
            // is closed once.
            unsafe { (self.api.close_v2)(self.handle) };
        }
    }

    struct Statement<'db> {
        api: Api,
        raw: *mut c_void,
        db: PhantomData<&'db ()>,
    }

    impl Statement<'_> {
        fn bind(&mut self, index: c_int, value: i64) -> Result<(), Error> {
            // SAFETY: `raw` is a live statement; SQLite checks the index.
            let code = unsafe { (self.api.bind_int64)(self.raw, index, value) };
            if code == SQLITE_OK { Ok(()) } else { Err(Error::Bad) }
        }

        /// Whether there is another row.
        fn step(&mut self) -> Result<bool, Error> {
            // SAFETY: `raw` is a live statement.
            match unsafe { (self.api.step)(self.raw) } {
                SQLITE_ROW => Ok(true),
                SQLITE_DONE => Ok(false),
                _ => Err(Error::Bad),
            }
        }

        fn column_type(&mut self, column: c_int) -> c_int {
            // SAFETY: `raw` is a live statement; a column out of range is
            // reported as NULL.
            unsafe { (self.api.column_type)(self.raw, column) }
        }

        /// The current row's value, if it is an integer.
        fn integer(&mut self, column: c_int) -> Option<i64> {
            // SAFETY: as in `column_type`.
            (self.column_type(column) == SQLITE_INTEGER).then(|| unsafe { (self.api.column_int64)(self.raw, column) })
        }

        /// The current row's value, if it is text: a copy of its bytes.
        fn text(&mut self, column: c_int) -> Option<Vec<u8>> {
            if self.column_type(column) != SQLITE_TEXT {
                return None;
            }
            // SAFETY: as in `column_type`.
            let data = unsafe { (self.api.column_text)(self.raw, column) };
            // SAFETY: as in `column_type`. Asked after `column_text`, so it is
            // the length of those UTF-8 bytes.
            let len = usize::try_from(unsafe { (self.api.column_bytes)(self.raw, column) }).ok()?;
            if data.is_null() {
                return None;
            }
            // SAFETY: SQLite holds `len` bytes at `data` until the statement
            // is stepped or finalized, and they are copied before either.
            Some(unsafe { std::slice::from_raw_parts(data, len) }.to_vec())
        }
    }

    impl Drop for Statement<'_> {
        fn drop(&mut self) {
            // SAFETY: `raw` came from `prepare_v2` (or is null, which is
            // allowed) and is finalized once.
            unsafe { (self.api.finalize)(self.raw) };
        }
    }

    /// A new folder, removed with all it holds when dropped.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(parent: &Path) -> Result<Self, Error> {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            fs::create_dir_all(parent).map_err(|_| Error::Bad)?;
            // A junction in its place would put the copy somewhere else.
            if !crate::extensions::is_plain_folder(parent) {
                return Err(Error::Bad);
            }
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
            let count = NEXT.fetch_add(1, Ordering::Relaxed);
            let folder = parent.join(format!("history-{}-{nanos}-{count}", std::process::id()));
            // Fails if the folder exists: what is removed later is only ours.
            fs::create_dir(&folder).map_err(|_| Error::Bad)?;
            Ok(Scratch(folder))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            // A virus scanner may hold a new file for a moment.
            for _ in 0..20 {
                if fs::remove_dir_all(&self.0).is_ok() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            log!("history import: could not remove the temporary copy");
        }
    }

    fn io_error(error: &io::Error) -> Error {
        let code = error.raw_os_error().and_then(|c| u32::try_from(c).ok());
        if code == Some(ERROR_SHARING_VIOLATION.0) || code == Some(ERROR_LOCK_VIOLATION.0) {
            Error::Locked
        } else {
            Error::Bad
        }
    }

    /// Reads `inner` until `stop` is set, then fails: a long copy ends.
    struct Stoppable<'a, R> {
        inner: R,
        stop: &'a AtomicBool,
    }

    impl<R: Read> Read for Stoppable<'_, R> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.stop.load(Ordering::Relaxed) {
                return Err(io::Error::other("stopped"));
            }
            self.inner.read(buffer)
        }
    }

    /// Copies `from` to the new file `to`, at most `cap` bytes. `false` if
    /// there is no `from`.
    fn copy(from: &Path, to: &Path, cap: u64, stop: &AtomicBool) -> Result<bool, Error> {
        // A link or another reparse point could stand for any file.
        if crate::extensions::plain_file_metadata(from).is_none() {
            return match fs::symlink_metadata(from) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
                _ => Err(Error::Bad),
            };
        }
        // Shared with readers, writers and deleters, so that a running
        // browser is not disturbed.
        let share = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0;
        let source = match OpenOptions::new().read(true).share_mode(share).open(from) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(io_error(&e)),
        };
        let mut target = OpenOptions::new().write(true).create_new(true).open(to).map_err(|_| Error::Bad)?;
        // Counted while copying: the file can grow after any earlier look.
        let mut source = Stoppable { inner: source.take(cap.saturating_add(1)), stop };
        let copied = io::copy(&mut source, &mut target).map_err(|e| io_error(&e))?;
        if copied > cap { Err(Error::TooBig) } else { Ok(true) }
    }

    /// `N` bytes of `file` from `at`.
    fn bytes_at<const N: usize>(file: &mut File, at: u64) -> Result<[u8; N], Error> {
        let mut bytes = [0; N];
        file.seek(SeekFrom::Start(at)).map_err(|_| Error::Bad)?;
        file.read_exact(&mut bytes).map_err(|_| Error::Bad)?;
        Ok(bytes)
    }

    /// Refuses a journal that must not be rolled back.
    ///
    /// - One that names a super-journal: rolling it back sends SQLite after
    ///   the file named in it (it deletes a super-journal that nothing refers
    ///   to any more), and that name may be any file's. A browser's history
    ///   has no use for one.
    /// - One whose first header says the database was over `cap`: rolling
    ///   back first makes the database that long (pages x page size), however
    ///   short the journal is, and `PRAGMA max_page_count` does not stop it.
    ///   The sizes in later headers are not used.
    fn check_journal(journal: &Path, cap: u64) -> Result<(), Error> {
        let mut file = match File::open(journal) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(Error::Bad),
        };
        let len = file.metadata().map_err(|_| Error::Bad)?.len();
        if len >= 8 && bytes_at(&mut file, len - 8)? == JOURNAL_MAGIC {
            return Err(Error::Bad);
        }
        // A shorter file has no whole header, and is not rolled back.
        if len >= 28 {
            let pages = u32::from_be_bytes(bytes_at(&mut file, 16)?);
            // 0 stands for the database's own page size.
            let page = match u32::from_be_bytes(bytes_at(&mut file, 24)?) {
                0 => MAX_PAGE_BYTES,
                page => page,
            };
            if u64::from(pages) * u64::from(page) > cap {
                return Err(Error::TooBig);
            }
        }
        Ok(())
    }

    /// A row of the query as a `Row`, or `None` if it must not be kept.
    fn row(statement: &mut Statement<'_>) -> Option<Row> {
        let url = String::from_utf8(statement.text(0)?).ok()?;
        let url = crate::history::without_userinfo(&url);
        if !crate::history::recordable(&url) {
            return None;
        }
        let title = statement.text(1).unwrap_or_default();
        let title = crate::history::clean_title(&String::from_utf8_lossy(&title));
        let micros = statement.integer(2)?.checked_sub(WEBKIT_UNIX_MICROS)?;
        let ts = u64::try_from(micros).ok()? / 1_000_000;
        Some(Row { url, title, ts })
    }

    /// Reads the copy at `path`.
    pub(super) fn query(path: &Path, limit: usize, time: Duration, stop: &AtomicBool) -> Result<Vec<Row>, Error> {
        let until = Until { at: Instant::now() + time, stop };
        // Read and write, on the copy only: SQLite has to roll a journal back
        // and to build the index of a write-ahead log.
        let db = Db::open(path, OPEN_READWRITE, &until)?;
        // Before anything reads the schema.
        db.harden_for_reading();
        // No temporary files: they would hold history outside the copy.
        db.exec(c"PRAGMA temp_store = MEMORY; PRAGMA mmap_size = 0; PRAGMA cell_size_check = ON;")?;

        // A table with pages of its own: not a view and not a virtual table.
        let mut table = db.prepare(
            c"SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'urls' COLLATE NOCASE AND rootpage > 0",
        )?;
        if !table.step()? {
            return Err(Error::Bad);
        }

        // No generated columns: computing one can take any time and memory,
        // within a single instruction that the deadline cannot interrupt.
        let mut columns = db.prepare(c"PRAGMA table_xinfo(urls)")?;
        while columns.step()? {
            // `hidden`: 0 for a column that is stored as it was written.
            if columns.integer(6) != Some(0) {
                return Err(Error::Bad);
            }
        }

        // What can be told in SQL is, so that `LIMIT` (which also bounds what
        // SQLite holds while sorting) counts rows that are kept. A row that
        // only `row` refuses still counts, so fewer may come back.
        let mut statement = db.prepare(
            c"SELECT url, CASE WHEN length(CAST(title AS BLOB)) < ?1 THEN substr(title, 1, ?2) END, last_visit_time
              FROM urls
              WHERE hidden = 0 AND typeof(url) = 'text' AND length(CAST(url AS BLOB)) <= ?3
                AND (url LIKE 'http://%' OR url LIKE 'https://%')
                AND typeof(last_visit_time) = 'integer' AND last_visit_time >= ?4
              ORDER BY last_visit_time DESC LIMIT ?5",
        )?;
        statement.bind(1, MAX_TITLE_BYTES)?;
        statement.bind(2, i64::try_from(crate::history::MAX_TITLE).unwrap_or(i64::MAX))?;
        statement.bind(3, i64::try_from(crate::url::MAX_URL_LEN).unwrap_or(i64::MAX))?;
        statement.bind(4, WEBKIT_UNIX_MICROS)?;
        statement.bind(5, i64::try_from(limit).unwrap_or(i64::MAX))?;

        let mut rows = Vec::new();
        let mut bytes = 0;
        while statement.step()? {
            let Some(row) = row(&mut statement) else { continue };
            bytes += row.url.len() + row.title.len();
            if bytes > MAX_TEXT_BYTES {
                break;
            }
            rows.push(row);
        }
        Ok(rows)
    }

    pub(super) fn read_with(
        profile: &Path,
        scratch: &Path,
        limit: usize,
        caps: &Caps,
        stop: &AtomicBool,
    ) -> Result<Vec<Row>, Error> {
        // Dropped last, after `query` has closed the database.
        let folder = Scratch::new(scratch)?;
        let database = folder.0.join("History");
        if !copy(&profile.join("History"), &database, caps.db, stop)? {
            return Err(Error::Missing);
        }
        // After the database, as SQLite's own order of writing asks. `-shm`
        // is left: it is rebuilt from the log.
        for name in ["History-wal", "History-journal"] {
            copy(&profile.join(name), &folder.0.join(name), caps.side, stop)?;
        }
        check_journal(&folder.0.join("History-journal"), caps.db)?;
        query(&database, limit, caps.time, stop)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::{
        CAPS, Caps, Db, JOURNAL_MAGIC, OPEN_CREATE, OPEN_READWRITE, Until, WEBKIT_UNIX_MICROS, query, read_with,
    };
    use super::{Error, Row, read};
    use std::ffi::CString;
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    const SCHEMA: &str = "CREATE TABLE urls(id INTEGER PRIMARY KEY, url LONGVARCHAR, title LONGVARCHAR,
        visit_count INTEGER DEFAULT 0, typed_count INTEGER DEFAULT 0, last_visit_time INTEGER NOT NULL,
        hidden INTEGER DEFAULT 0);";

    /// A made-up profile folder and a scratch folder, removed when dropped.
    struct Case {
        root: PathBuf,
        profile: PathBuf,
        scratch: PathBuf,
    }

    impl Case {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let count = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!("taser-history-db-test-{}-{count}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let case = Case { profile: root.join("profile"), scratch: root.join("scratch"), root };
            fs::create_dir_all(&case.profile).unwrap();
            fs::create_dir_all(&case.scratch).unwrap();
            case
        }

        fn file(&self, name: &str) -> PathBuf {
            self.profile.join(name)
        }

        fn assert_scratch_empty(&self) {
            assert_eq!(fs::read_dir(&self.scratch).unwrap().count(), 0, "a copy was left behind");
        }

        fn read_with(&self, limit: usize, caps: &Caps) -> Result<Vec<Row>, Error> {
            let result = read_with(&self.profile, &self.scratch, limit, caps, &RUN_ON);
            self.assert_scratch_empty();
            result
        }

        fn read(&self, limit: usize) -> Result<Vec<Row>, Error> {
            let result = read(&self.profile, &self.scratch, limit, &RUN_ON);
            self.assert_scratch_empty();
            result
        }
    }

    impl Drop for Case {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    /// The flag of a read nobody stops.
    static RUN_ON: AtomicBool = AtomicBool::new(false);

    fn deadline() -> Until<'static> {
        Until { at: Instant::now() + Duration::from_secs(60), stop: &RUN_ON }
    }

    fn writer<'a>(case: &Case, until: &'a Until<'_>) -> Db<'a> {
        Db::open(&case.file("History"), OPEN_READWRITE | OPEN_CREATE, until).unwrap()
    }

    fn run(db: &Db<'_>, sql: &str) {
        db.exec(&CString::new(sql).unwrap()).unwrap_or_else(|e| panic!("{e:?}: {sql}"));
    }

    fn make(case: &Case, sql: &str) {
        let deadline = deadline();
        run(&writer(case, &deadline), sql);
    }

    fn webkit(unix: i64) -> i64 {
        WEBKIT_UNIX_MICROS + unix * 1_000_000
    }

    /// An `INSERT` of one row; `url` and `title` are SQL expressions.
    fn insert(url: &str, title: &str, time: &str, hidden: &str) -> String {
        format!("INSERT INTO urls(url, title, last_visit_time, hidden) VALUES({url}, {title}, {time}, {hidden});")
    }

    fn visit(url: &str, title: &str, unix: i64) -> String {
        insert(&format!("'{url}'"), &format!("'{title}'"), &webkit(unix).to_string(), "0")
    }

    fn urls(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.url.as_str()).collect()
    }

    #[test]
    fn newest_first_up_to_the_limit() {
        let case = Case::new();
        let rows = [
            visit("https://b.example/", "B", 200),
            visit("http://c.example/x?q=1#f", "C ğüşİ", 300),
            visit("https://a.example/", "A", 100),
        ];
        make(&case, &format!("{SCHEMA}{}", rows.concat()));
        let before = fs::read(case.file("History")).unwrap();
        let modified = fs::metadata(case.file("History")).unwrap().modified().unwrap();

        let all = case.read(10).unwrap();
        assert_eq!(urls(&all), ["http://c.example/x?q=1#f", "https://b.example/", "https://a.example/"]);
        assert_eq!(all[0], Row { url: "http://c.example/x?q=1#f".into(), title: "C ğüşİ".into(), ts: 300 });
        assert_eq!(urls(&case.read(2).unwrap()), ["http://c.example/x?q=1#f", "https://b.example/"]);
        assert_eq!(case.read(0).unwrap(), []);
        assert_eq!(case.read(usize::MAX).unwrap().len(), 3);

        assert_eq!(fs::read(case.file("History")).unwrap(), before, "the source was written to");
        assert_eq!(fs::metadata(case.file("History")).unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read_dir(&case.profile).unwrap().count(), 1);
    }

    #[test]
    fn reads_what_is_only_in_the_write_ahead_log() {
        let case = Case::new();
        let deadline = deadline();
        // Stays open, like a running browser.
        let db = writer(&case, &deadline);
        run(&db, "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;");
        run(&db, &format!("{SCHEMA}{}", visit("https://wal.example/", "W", 5)));
        let log = fs::read(case.file("History-wal")).unwrap();
        assert!(!log.is_empty());

        // The database file alone does not have the table yet.
        let alone = Case::new();
        fs::copy(case.file("History"), alone.file("History")).unwrap();
        assert_eq!(alone.read(10), Err(Error::Bad));

        assert_eq!(urls(&case.read(10).unwrap()), ["https://wal.example/"]);
        assert_eq!(fs::read(case.file("History-wal")).unwrap(), log, "the source was written to");
    }

    #[test]
    fn rolls_an_unfinished_transaction_back_on_the_copy() {
        let case = Case::new();
        let deadline = deadline();
        let db = writer(&case, &deadline);
        run(&db, SCHEMA);
        for n in 0..300 {
            run(&db, &visit(&format!("https://old.example/{n}"), &"t".repeat(200), n));
        }
        // With no cache to speak of, the unfinished change reaches the file.
        run(&db, "PRAGMA cache_size = 1; BEGIN; UPDATE urls SET url = replace(url, 'old', 'new');");
        let journal = fs::read(case.file("History-journal")).unwrap();
        let database = fs::read(case.file("History")).unwrap();
        assert!(database.windows(11).any(|w| w == b"new.example"), "nothing was spilled");

        let rows = case.read(1000).unwrap();
        assert_eq!(rows.len(), 300);
        assert!(rows.iter().all(|r| r.url.starts_with("https://old.example/")));
        assert_eq!(fs::read(case.file("History")).unwrap(), database);
        assert_eq!(fs::read(case.file("History-journal")).unwrap(), journal);
        run(&db, "ROLLBACK;");
    }

    #[test]
    fn refuses_a_journal_that_names_another_file() {
        let case = Case::new();
        make(&case, &format!("{SCHEMA}{}", visit("https://a.example/", "A", 1)));
        let mut journal = vec![1; 64];
        journal.extend_from_slice(&JOURNAL_MAGIC);
        fs::write(case.file("History-journal"), journal).unwrap();
        assert_eq!(case.read(10), Err(Error::Bad));
    }

    #[test]
    fn leaves_hidden_and_other_than_web_rows_out() {
        let case = Case::new();
        let time = webkit(1).to_string();
        let mut sql = SCHEMA.to_string();
        for url in ["ftp://x/", "file:///c:/x", "javascript:alert(1)", "chrome://settings/", "data:text/html,x", ""] {
            sql += &visit(url, "no", 9);
        }
        sql += &visit("http://xb.ui/index.html", "no", 0);
        sql += &insert("'https://hidden.example/'", "'no'", &time, "1");
        sql += &insert("'https://unknown.example/'", "'no'", &time, "NULL");
        sql += &insert("'https://control.example/' || char(10)", "'no'", &time, "0");
        sql += &visit("https://user:secret@login.example/p", "a\tb", 2);
        sql += &visit("HTTPS://UPPER.example/", "u", 1);
        make(&case, &sql);
        let rows = case.read(100).unwrap();
        assert_eq!(urls(&rows), ["https://login.example/p", "HTTPS://UPPER.example/"]);
        assert_eq!(rows[0].title, "ab");
        // Rows left out by the query do not use up the limit.
        assert_eq!(urls(&case.read(1).unwrap()), ["https://login.example/p"]);
    }

    #[test]
    fn survives_wrong_types_nulls_and_long_values() {
        let case = Case::new();
        let time = webkit(7).to_string();
        // No declared types and no NOT NULL: every value stays what it is.
        let mut sql = "CREATE TABLE urls(url, title, last_visit_time, hidden);".to_string();
        for url in ["5", "NULL", "x'68747470'", "CAST(x'687474703a2f2fff2f' AS TEXT)"] {
            sql += &insert(url, "'no'", &time, "0");
        }
        for bad in ["'soon'", "NULL", "1.5", "0", "-9223372036854775808"] {
            sql += &insert("'https://time.example/'", "'no'", bad, "0");
        }
        sql += &insert("'https://long.example/' || hex(zeroblob(5000))", "'no'", &time, "0");
        sql += &insert("'https://null.example/'", "NULL", &time, "0");
        sql += &insert("'https://blob.example/'", "x'00ff'", &(webkit(6).to_string()), "0");
        sql +=
            &insert("'https://title.example/'", "replace(hex(zeroblob(2000)), '0', 'ş')", &webkit(5).to_string(), "0");
        sql += &insert("'https://far.example/'", "''", &i64::MAX.to_string(), "0");
        make(&case, &sql);

        let rows = case.read(100).unwrap();
        assert_eq!(
            urls(&rows),
            ["https://far.example/", "https://null.example/", "https://blob.example/", "https://title.example/"]
        );
        assert_eq!(rows[0].ts, ((i64::MAX - WEBKIT_UNIX_MICROS) / 1_000_000) as u64);
        assert_eq!((rows[1].title.as_str(), rows[2].title.as_str()), ("", ""));
        assert_eq!(rows[3].title, "ş".repeat(512));
    }

    #[test]
    fn refuses_a_value_over_sqlites_length_limit() {
        let case = Case::new();
        let title = "CAST(zeroblob(9000000) AS TEXT)";
        let row = insert("'https://a.example/'", title, &webkit(1).to_string(), "0");
        let deadline = deadline();
        let db = writer(&case, &deadline);
        db.allow_long_values();
        run(&db, &format!("{SCHEMA}{row}"));
        drop(db);
        assert_eq!(case.read(10), Err(Error::Bad));
    }

    #[test]
    fn refuses_what_is_not_a_history_database() {
        let case = Case::new();
        for content in [Vec::new(), b"not a database".to_vec(), vec![0xa5; 8192]] {
            fs::write(case.file("History"), content).unwrap();
            assert_eq!(case.read(10), Err(Error::Bad));
        }
        for sql in ["CREATE TABLE other(a);", "CREATE TABLE urls(url, title);"] {
            fs::remove_file(case.file("History")).unwrap();
            make(&case, sql);
            assert_eq!(case.read(10), Err(Error::Bad), "{sql}");
        }

        // A good file cut in half.
        fs::remove_file(case.file("History")).unwrap();
        let rows: String = (0..300).map(|n| visit(&format!("https://a.example/{n}"), "t", n)).collect();
        make(&case, &format!("{SCHEMA}BEGIN;{rows}COMMIT;"));
        let whole = fs::read(case.file("History")).unwrap();
        fs::write(case.file("History"), &whole[..whole.len() / 2]).unwrap();
        assert_eq!(case.read(1000), Err(Error::Bad));
    }

    #[test]
    fn refuses_a_view_as_urls_and_ignores_triggers() {
        let case = Case::new();
        make(
            &case,
            "CREATE VIEW urls AS WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
             SELECT 'https://a.example/' AS url, '' AS title, i AS last_visit_time, 0 AS hidden FROM n;",
        );
        assert_eq!(case.read(10), Err(Error::Bad));

        fs::remove_file(case.file("History")).unwrap();
        let trigger = "CREATE TRIGGER t AFTER INSERT ON urls BEGIN DELETE FROM urls; END;";
        make(&case, &format!("{SCHEMA}{}{trigger}", visit("https://a.example/", "A", 1)));
        assert_eq!(case.read(10).unwrap().len(), 1);
    }

    #[test]
    fn stops_when_the_time_is_up() {
        let case = Case::new();
        let rows: String = (0..2000).map(|n| visit(&format!("https://a.example/{n}"), "t", n)).collect();
        make(&case, &format!("{SCHEMA}BEGIN;{rows}COMMIT;"));
        assert_eq!(case.read_with(10, &Caps { time: Duration::ZERO, ..CAPS }), Err(Error::Bad));
        assert_eq!(case.read(10).unwrap().len(), 10);
    }

    #[test]
    fn says_missing() {
        let case = Case::new();
        assert_eq!(case.read(10), Err(Error::Missing));
        fs::remove_dir(&case.profile).unwrap();
        assert_eq!(case.read(10), Err(Error::Missing));
    }

    #[test]
    fn says_locked() {
        let case = Case::new();
        make(&case, SCHEMA);
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(case.file("History")).unwrap();
        assert_eq!(case.read(10), Err(Error::Locked));
        drop(held);
        assert_eq!(case.read(10), Ok(Vec::new()));

        // A side file held after the database was already copied.
        fs::write(case.file("History-journal"), [0; 32]).unwrap();
        let _held = fs::OpenOptions::new().read(true).share_mode(0).open(case.file("History-journal")).unwrap();
        assert_eq!(case.read(10), Err(Error::Locked));
    }

    #[test]
    fn says_too_big() {
        let case = Case::new();
        make(&case, SCHEMA);
        let size = fs::metadata(case.file("History")).unwrap().len();
        assert_eq!(case.read_with(10, &Caps { db: size - 1, ..CAPS }), Err(Error::TooBig));
        assert_eq!(case.read_with(10, &Caps { db: size, ..CAPS }), Ok(Vec::new()));
        for name in ["History-wal", "History-journal"] {
            fs::write(case.file(name), [0; 101]).unwrap();
            assert_eq!(case.read_with(10, &Caps { side: 100, ..CAPS }), Err(Error::TooBig), "{name}");
            fs::remove_file(case.file(name)).unwrap();
        }
    }

    /// A journal of one header (or two) and no pages.
    fn journal(headers: &[(u32, u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for &(pages, page_size) in headers {
            bytes.extend_from_slice(&JOURNAL_MAGIC);
            // Records, checksum seed, database pages, sector size, page size.
            for value in [0, 0, pages, 512, page_size] {
                bytes.extend_from_slice(&value.to_be_bytes());
            }
            bytes.resize(bytes.len().next_multiple_of(512).max(1024), 0);
        }
        bytes
    }

    #[test]
    fn refuses_a_journal_that_would_grow_the_copy() {
        let case = Case::new();
        make(&case, &format!("{SCHEMA}{}", visit("https://a.example/", "A", 1)));
        let caps = Caps { db: 1 << 20, ..CAPS };
        for header in [(20_000, 4096), (u32::MAX, 65_536), (20_000, 512), (17, 0)] {
            fs::write(case.file("History-journal"), journal(&[header])).unwrap();
            assert_eq!(case.read_with(10, &caps), Err(Error::TooBig), "{header:?}");
        }
        // Within the cap, the journal is left to SQLite.
        fs::write(case.file("History-journal"), journal(&[(2, 4096)])).unwrap();
        assert_eq!(case.read_with(10, &caps).unwrap().len(), 1);

        // What the check relies on: only the first header gives the length.
        let size = fs::metadata(case.file("History")).unwrap().len();
        fs::write(case.file("History-journal"), journal(&[(2, 4096), (20_000, 4096)])).unwrap();
        make(&case, "SELECT count(*) FROM urls;");
        assert!(!case.file("History-journal").exists(), "the journal was not rolled back");
        assert_eq!(fs::metadata(case.file("History")).unwrap().len(), size);
    }

    #[test]
    fn never_writes_a_log_into_the_copy() {
        let source = Case::new();
        let deadline = deadline();
        let db = writer(&source, &deadline);
        run(&db, "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;");
        run(&db, &format!("{SCHEMA}{}", visit("https://wal.example/", "W", 5)));
        // The two files as a copy of them, which closing could write into.
        let copy = Case::new();
        for name in ["History", "History-wal"] {
            fs::copy(source.file(name), copy.file(name)).unwrap();
        }
        let database = fs::read(copy.file("History")).unwrap();
        assert_eq!(query(&copy.file("History"), 10, CAPS.time, &RUN_ON).unwrap().len(), 1);
        assert_eq!(fs::read(copy.file("History")).unwrap(), database);
    }

    #[test]
    fn refuses_generated_columns_and_leaves_long_titles_unread() {
        let case = Case::new();
        for kind in ["VIRTUAL", "STORED"] {
            let _ = fs::remove_file(case.file("History"));
            let schema = format!("CREATE TABLE urls(url, title, last_visit_time, hidden, g AS (url || 'x') {kind});");
            make(&case, &schema);
            assert_eq!(case.read(10), Err(Error::Bad), "{kind}");
        }

        fs::remove_file(case.file("History")).unwrap();
        let long = |bytes: u32| format!("replace(hex(zeroblob({bytes})), '00', 'a')");
        let first = insert("'https://long.example/'", &long(65_536), &webkit(2).to_string(), "0");
        let second = insert("'https://kept.example/'", &long(65_535), &webkit(1).to_string(), "0");
        make(&case, &format!("{SCHEMA}{first}{second}"));
        let rows = case.read(10).unwrap();
        assert_eq!((rows[0].title.len(), rows[1].title.len()), (0, 512));
    }

    #[test]
    fn refuses_a_virtual_table_posing_as_a_table() {
        let case = Case::new();
        let deadline = deadline();
        let db = writer(&case, &deadline);
        run(&db, "CREATE VIRTUAL TABLE urls USING fts5(url, title, last_visit_time, hidden);");
        db.allow_schema_edits();
        run(&db, "PRAGMA writable_schema = ON; UPDATE sqlite_master SET rootpage = 2 WHERE name = 'urls';");
        drop(db);

        // It passes for a table with pages of its own, and works,
        let posing = c"SELECT url FROM urls";
        let db = writer(&case, &deadline);
        run(&db, "SELECT CASE WHEN rootpage > 0 THEN 1 END FROM sqlite_master WHERE name = 'urls';");
        assert_eq!(db.exec(posing), Ok(()));
        drop(db);
        // until the modules are gone.
        let db = writer(&case, &deadline);
        db.harden_for_reading();
        assert_eq!(db.exec(posing), Err(Error::Bad));
        drop(db);
        assert_eq!(case.read(10), Err(Error::Bad));
    }

    #[test]
    fn does_not_follow_links() {
        let case = Case::new();
        let other = Case::new();
        make(&other, &format!("{SCHEMA}{}", visit("https://elsewhere.example/", "E", 1)));
        let link = |target: PathBuf, name: &str| std::os::windows::fs::symlink_file(target, case.file(name));
        if let Err(e) = link(other.file("History"), "History") {
            // ERROR_PRIVILEGE_NOT_HELD: no developer mode and not elevated.
            assert_eq!(e.raw_os_error(), Some(1314), "{e}");
            eprintln!("skipped: this account may not make symbolic links");
            return;
        }
        assert_eq!(case.read(10), Err(Error::Bad));
        fs::remove_file(case.file("History")).unwrap();

        link(other.file("nothing"), "History").unwrap();
        assert_eq!(case.read(10), Err(Error::Bad));
        fs::remove_file(case.file("History")).unwrap();

        make(&case, SCHEMA);
        for name in ["History-wal", "History-journal"] {
            link(other.file("History"), name).unwrap();
            assert_eq!(case.read(10), Err(Error::Bad), "{name}");
            fs::remove_file(case.file(name)).unwrap();
        }
    }

    #[test]
    fn a_stopped_read_returns_nothing_and_leaves_no_copy() {
        let case = Case::new();
        make(&case, &format!("{SCHEMA} {}", insert("'https://a.example/'", "'A'", "13300000000000000", "0")));
        let stop = AtomicBool::new(true);
        assert_eq!(read(&case.profile, &case.scratch, 10, &stop), Err(Error::Stopped));
        case.assert_scratch_empty();
        // SQLite itself gives up too, and not at its deadline.
        let deadline = deadline();
        let db = writer(&case, &deadline);
        run(
            &db,
            "CREATE TABLE big(n); WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c LIMIT 200000)
             INSERT INTO big SELECT n FROM c;",
        );
        drop(db);
        let halt = Until { at: Instant::now() + Duration::from_secs(60), stop: &stop };
        let db = writer(&case, &halt);
        assert_eq!(db.exec(c"SELECT count(*) FROM big a, big b;"), Err(Error::Bad));
    }

    #[test]
    fn a_link_in_the_place_of_the_copy_folder_is_refused() {
        let case = Case::new();
        make(&case, &format!("{SCHEMA} {}", insert("'https://a.example/'", "'A'", "13300000000000000", "0")));
        let outside = case.root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::remove_dir(&case.scratch).unwrap();
        junction(&case.scratch, &outside);
        assert_eq!(read(&case.profile, &case.scratch, 10, &RUN_ON), Err(Error::Bad));
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "nothing was put behind the link");
        fs::remove_dir(&case.scratch).unwrap();
    }

    /// Makes `folder` a junction to `outside` (no rights needed for one).
    fn junction(folder: &std::path::Path, outside: &std::path::Path) {
        let made = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(folder)
            .arg(outside)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }
}
