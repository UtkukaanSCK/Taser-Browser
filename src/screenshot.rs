//! Screenshot (Ctrl+Shift+S and the menu): the part of the active page on
//! screen (its reader view while that is up), as a PNG in the download folder.
//! The whole page's (`full_page`, the menu) is saved the same way.
//!
//! `native::capture_visible` takes it, a thread writes it, never over a file
//! that is there, and the window says where it went. Nothing else records it:
//! it is in no list and no history, in a private window too. The name is made
//! of the date and time alone, so nothing of the page is in it.
//!
//! It is written as `<name>.png.part` and renamed when it is whole on disk, so
//! a crash or a power cut leaves no half picture under a picture's name. A
//! whole one that cannot be renamed stays as the `.part` file, and the window
//! says under which name. Quitting waits up to 2 s for a write under way
//! (`flush_now`); one that takes longer is cut off, which can leave the `.part`
//! file, or nothing at all when the drive had not answered yet.

use crate::app::{App, UserEvent};
use crate::i18n;
use crate::native::{self, LocalTime};
use crate::page_tools;
use crate::settings::DownloadDirs;
use crate::win::WinId;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};
use tao::event_loop::EventLoopProxy;

/// Names tried for one second's screenshots before giving up.
const NAME_TRIES: u32 = 100;

/// Attempts at giving a written file its name, and the pause between them:
/// about a second in all, as a virus scanner or indexer may hold a new file
/// open. Quitting waits 2 s for the thread that does this.
const MOVE_TRIES: u32 = 11;
const MOVE_PAUSE: Duration = Duration::from_millis(100);

/// One end for each thread writing a screenshot: it closes when the thread is
/// done.
static WRITERS: Mutex<Vec<Receiver<()>>> = Mutex::new(Vec::new());

/// Where a screenshot that is whole on disk is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// Under a picture's name.
    Named(PathBuf),
    /// Still as `<name>.png.part`: it could not be renamed.
    Part(PathBuf),
}

/// A screenshot that was saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub kept: Kept,
    /// Not all of the page: it was too large (`full_page`).
    pub cut: bool,
}

/// Saves what the active tab shows.
pub fn take(app: &mut App) {
    let folders = crate::settings::download_dir_in_effect(app);
    let Some(view) = app.shown_page() else {
        return page_tools::say(app, i18n::t("screenshot.not-a-page"));
    };
    let stem = new_stem();
    let (proxy, win) = (app.proxy().clone(), app.win_id());
    native::capture_visible(view, move |png| write(proxy, win, folders, stem, false, move || png));
}

/// Saves the PNG `picture` gives as a new screenshot, on a thread of its own,
/// and tells window `win` where it is, or that there is none. `cut`: it is not
/// all of the page.
pub(crate) fn write(
    proxy: EventLoopProxy<UserEvent>,
    win: WinId,
    folders: DownloadDirs,
    stem: String,
    cut: bool,
    picture: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
) {
    // The thread ends with its one file; nothing of Taser's own is written
    // there.
    let done = proxy.clone();
    let (written, writer) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name("xb-screenshot".into()).spawn(move || {
        // All of it here, not on the UI thread: a large picture takes a while
        // to read, and finding out whether the chosen folder is there can wait
        // for a sleeping or unplugged drive.
        let saved = picture()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "there is no picture"))
            .and_then(|png| {
                let folder = folders.pick();
                let folder =
                    folder.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "there is no download folder"))?;
                save(Path::new(&folder), &stem, &png)
            })
            .map_err(|e| log!("cannot save the screenshot: {e}"))
            .ok();
        drop(written);
        let _ = done.send_event(UserEvent::Screenshot(win, saved.map(|kept| Saved { kept, cut })));
    });
    if let Err(e) = spawned {
        log!("cannot save the screenshot: {e}");
        let _ = proxy.send_event(UserEvent::Screenshot(win, None));
        return;
    }
    let mut writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
    writers.retain(|w| w.try_recv() != Err(TryRecvError::Disconnected));
    writers.push(writer);
}

/// Waits, at most `timeout`, for the screenshots being written. False if one
/// is still not on disk.
pub fn flush_now(timeout: Duration) -> bool {
    let writers = std::mem::take(&mut *WRITERS.lock().unwrap_or_else(PoisonError::into_inner));
    all_done(&writers, timeout)
}

/// Whether every one of `writers` closed within `timeout`, all together.
fn all_done(writers: &[Receiver<()>], timeout: Duration) -> bool {
    let start = Instant::now();
    writers
        .iter()
        .all(|w| w.recv_timeout(timeout.saturating_sub(start.elapsed())) == Err(RecvTimeoutError::Disconnected))
}

/// Tells the user where the screenshot is, or that there is none.
pub fn on_saved(app: &mut App, saved: Option<Saved>) {
    page_tools::say(app, &said(saved.as_ref()));
}

/// The line about `saved`, with the file's name and folder as plain text.
fn said(saved: Option<&Saved>) -> String {
    let line = saved.and_then(|saved| {
        let (Kept::Named(path) | Kept::Part(path)) = &saved.kept;
        let (name, folder) = (path.file_name()?.to_string_lossy(), path.parent()?.to_string_lossy());
        Some(match (&saved.kept, saved.cut) {
            (Kept::Named(_), false) => i18n::tf("screenshot.saved", &[("name", &name), ("folder", &folder)]),
            (Kept::Named(_), true) => i18n::tf("screenshot.saved-part", &[("name", &name), ("folder", &folder)]),
            (Kept::Part(_), false) => i18n::tf("screenshot.kept", &[("name", &name), ("folder", &folder)]),
            (Kept::Part(_), true) => i18n::tf("screenshot.kept-part", &[("name", &name), ("folder", &folder)]),
        })
    });
    line.unwrap_or_else(|| i18n::t("screenshot.failed").to_owned())
}

/// The name, without `.png`, of a screenshot taken now.
pub(crate) fn new_stem() -> String {
    stem(native::local_time())
}

fn stem(t: LocalTime) -> String {
    format!("Taser {:04}-{:02}-{:02} {:02}.{:02}.{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// Writes `png` as `<stem>.png` in `folder`, or `<stem> (2).png` and so on. A
/// file that is there is never opened or replaced, and the picture has its name
/// only once it is whole on disk. If it cannot be written whole nothing is left
/// behind (an error); if it cannot be given a name it stays as the `.part` file.
pub(crate) fn save(folder: &Path, stem: &str, png: &[u8]) -> io::Result<Kept> {
    save_with(folder, stem, |file| file.write_all(png))
}

/// `save`, with what writes the picture's bytes given.
fn save_with(folder: &Path, stem: &str, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<Kept> {
    let (part, mut file) = new_part(folder, stem)?;
    let written = write(&mut file).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        // Half a picture is of no use.
        if let Err(left) = std::fs::remove_file(&part) {
            log!("cannot delete the unfinished screenshot: {left}");
        }
        return Err(e);
    }
    // This is the only whole copy of what was on screen: it is never deleted.
    match give_name(&part, folder, stem) {
        Ok(path) => Ok(Kept::Named(path)),
        // Something else took the file away: there is nothing to point at.
        Err(e) if matches!(part.try_exists(), Ok(false)) => Err(e),
        Err(e) => {
            log!("cannot name the screenshot, it is left as a .part file: {e}");
            Ok(Kept::Part(part))
        }
    }
}

fn file_name(stem: &str, n: u32) -> String {
    if n == 1 { format!("{stem}.png") } else { format!("{stem} ({n}).png") }
}

fn all_taken() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, "every name for this second is taken")
}

/// A new, empty file to write into, never one that is there. Its name ends in
/// `.part`, so one that is left behind is not taken for a picture.
fn new_part(folder: &Path, stem: &str) -> io::Result<(PathBuf, File)> {
    for n in 1..=NAME_TRIES {
        let path = folder.join(format!("{}.part", file_name(stem, n)));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(all_taken())
}

/// Renames `part` to the first of the names for `stem` that nothing has.
fn give_name(part: &Path, folder: &Path, stem: &str) -> io::Result<PathBuf> {
    let mut tries = 1;
    let mut n = 1;
    while n <= NAME_TRIES {
        let path = folder.join(file_name(stem, n));
        match move_new(part, &path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(_) if tries < MOVE_TRIES => {
                tries += 1;
                std::thread::sleep(MOVE_PAUSE);
            }
            Err(e) => return Err(e),
        }
    }
    Err(all_taken())
}

/// Renames `from` to `to` unless something is there under that name, which
/// `std::fs::rename` would replace: the check and the rename are one call.
#[cfg(windows)]
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
    use windows::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
    use windows::core::PCWSTR;
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both are NUL-terminated UTF-16 strings in bindings that outlive
    // the call, which reads them and keeps neither.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), MOVEFILE_WRITE_THROUGH) }.map_err(|e| {
        if e.code() == ERROR_ALREADY_EXISTS.to_hresult() || e.code() == ERROR_FILE_EXISTS.to_hresult() {
            io::ErrorKind::AlreadyExists.into()
        } else {
            io::Error::other(e)
        }
    })
}

/// `path` as a Windows call takes it at any length: absolute, and in the
/// `\\?\` form for a path on a drive (as the standard library opens files).
#[cfg(windows)]
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    let full = std::path::absolute(path)?;
    let on_drive =
        matches!(full.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)));
    let mut out: Vec<u16> = if on_drive { r"\\?\".encode_utf16().collect() } else { Vec::new() };
    out.extend(full.as_os_str().encode_wide());
    if out.contains(&0) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a NUL in the path"));
    }
    out.push(0);
    Ok(out)
}

/// Elsewhere (macOS, where this compiles but does not run yet) a second link
/// is what fails when the name is taken.
#[cfg(not(windows))]
fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to)?;
    let _ = std::fs::remove_file(from);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_screenshot_after_the_time_it_was_taken() {
        let t = LocalTime { year: 2026, month: 1, day: 2, hour: 3, minute: 4, second: 5 };
        assert_eq!(stem(t), "Taser 2026-01-02 03.04.05");
    }

    #[test]
    fn waits_for_a_write_under_way_but_not_for_ever() {
        let (written, writer) = mpsc::channel::<()>();
        let writers = [writer];
        assert!(!all_done(&writers, Duration::from_millis(20)), "still writing");
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(written);
        });
        assert!(all_done(&writers, Duration::from_secs(10)));
        assert!(all_done(&[], Duration::ZERO), "nothing to wait for");
        thread.join().unwrap();
    }

    #[test]
    fn never_writes_over_a_file_that_is_there() {
        let dir = crate::store::tests::temp_dir("screenshot");
        let first = named(save(&dir, "shot", b"one").unwrap());
        let second = named(save(&dir, "shot", b"two").unwrap());
        assert_eq!(first, dir.join("shot.png"));
        assert_eq!(second, dir.join("shot (2).png"));
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        for n in 3..=NAME_TRIES {
            std::fs::write(dir.join(format!("shot ({n}).png")), b"old").unwrap();
        }
        assert_eq!(save(&dir, "shot", b"more").unwrap(), Kept::Part(dir.join("shot.png.part")));
        assert!(save(&dir.join("not there"), "shot", b"x").is_err());
        assert_eq!(parts(&dir), ["shot.png.part"], "the picture that got no name is kept");
        assert_eq!(std::fs::read(dir.join("shot.png.part")).unwrap(), b"more");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn named(kept: Kept) -> PathBuf {
        match kept {
            Kept::Named(path) => path,
            Kept::Part(path) => panic!("got no name: {}", path.display()),
        }
    }

    /// The names in `dir` that end in `.part`.
    fn parts(dir: &Path) -> Vec<String> {
        let entries = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned());
        entries.filter(|n| n.ends_with(".part")).collect()
    }

    #[test]
    fn has_its_name_only_when_it_is_whole() {
        let dir = crate::store::tests::temp_dir("screenshot-whole");
        let saved = save_with(&dir, "shot", |file| {
            file.write_all(b"half")?;
            assert!(!dir.join("shot.png").exists(), "not under the picture's name while being written");
            assert_eq!(parts(&dir), ["shot.png.part"]);
            file.write_all(b" and half")
        })
        .unwrap();
        assert_eq!(std::fs::read(named(saved)).unwrap(), b"half and half");
        assert_eq!(parts(&dir), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_write_leaves_nothing_behind() {
        let dir = crate::store::tests::temp_dir("screenshot-failed");
        let failed = save_with(&dir, "shot", |file| {
            file.write_all(b"half")?;
            Err(io::Error::other("the disk is full"))
        });
        assert_eq!(failed.unwrap_err().to_string(), "the disk is full");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `part`, open so that it can be read but not renamed, as another
    /// program may hold a new file.
    #[cfg(windows)]
    fn hold(part: &Path) -> File {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE, without FILE_SHARE_DELETE.
        OpenOptions::new().read(true).share_mode(1 | 2).open(part).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_picture_held_for_a_moment_gets_its_name() {
        let dir = crate::store::tests::temp_dir("screenshot-held");
        let mut holder = None;
        let saved = save_with(&dir, "shot", |file| {
            file.write_all(b"whole")?;
            let held = hold(&dir.join("shot.png.part"));
            holder = Some(std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                drop(held);
            }));
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read(named(saved)).unwrap(), b"whole");
        assert_eq!(parts(&dir), Vec::<String>::new());
        holder.unwrap().join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn a_whole_picture_that_cannot_be_renamed_is_kept() {
        let dir = crate::store::tests::temp_dir("screenshot-kept");
        let mut held = None;
        let saved = save_with(&dir, "shot", |file| {
            file.write_all(b"whole")?;
            held = Some(hold(&dir.join("shot.png.part")));
            Ok(())
        });
        assert_eq!(saved.unwrap(), Kept::Part(dir.join("shot.png.part")), "the caller is told where it is");
        assert!(!dir.join("shot.png").exists());
        assert_eq!(std::fs::read(dir.join("shot.png.part")).unwrap(), b"whole");
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_picture_that_is_gone_is_not_called_kept() {
        let dir = crate::store::tests::temp_dir("screenshot-gone");
        let gone = save_with(&dir, "shot", |file| {
            file.write_all(b"whole")?;
            std::fs::remove_file(dir.join("shot.png.part"))
        });
        assert!(gone.is_err(), "{gone:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_line_names_the_file_that_holds_the_picture() {
        let folder = Path::new("shots &amp; more");
        let name = "shot.png.part";
        let line = |kept: fn(PathBuf) -> Kept, cut| said(Some(&Saved { kept: kept(folder.join(name)), cut }));
        let lines =
            [line(Kept::Named, false), line(Kept::Named, true), line(Kept::Part, false), line(Kept::Part, true)];
        for (i, line) in lines.iter().enumerate() {
            assert!(line.contains(name) && line.contains("shots &amp; more"), "{line}");
            assert!(!lines[..i].contains(line), "each says something else: {line}");
        }
    }

    #[test]
    fn a_part_file_or_folder_that_is_there_is_left_alone() {
        let dir = crate::store::tests::temp_dir("screenshot-there");
        // Left by a write that was cut off, and a folder under a picture's name.
        std::fs::write(dir.join("shot.png.part"), b"cut off").unwrap();
        std::fs::create_dir(dir.join("shot.png")).unwrap();
        assert_eq!(save(&dir, "shot", b"new").unwrap(), Kept::Named(dir.join("shot (2).png")));
        assert_eq!(std::fs::read(dir.join("shot.png.part")).unwrap(), b"cut off");
        assert!(dir.join("shot.png").is_dir());
        assert_eq!(parts(&dir), ["shot.png.part"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_taken_name_is_not_moved_onto() {
        let dir = crate::store::tests::temp_dir("screenshot-move");
        let (from, to) = (dir.join("from"), dir.join("to"));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"old").unwrap();
        assert_eq!(move_new(&from, &to).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!((std::fs::read(&from).unwrap(), std::fs::read(&to).unwrap()), (b"new".to_vec(), b"old".to_vec()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_in_a_folder_past_the_old_path_limit() {
        let dir = crate::store::tests::temp_dir("screenshot-long");
        let long = dir.join("a".repeat(150)).join("b".repeat(150));
        std::fs::create_dir_all(&long).unwrap();
        let first = named(save(&long, "shot", b"one").unwrap());
        assert_eq!(first, long.join("shot.png"));
        assert_eq!(save(&long, "shot", b"two").unwrap(), Kept::Named(long.join("shot (2).png")));
        assert_eq!(std::fs::read(first).unwrap(), b"one");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
