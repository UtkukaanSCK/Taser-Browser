//! Screenshot (Ctrl+Shift+S and the menu): the part of the active page on
//! screen (its reader view while that is up), as a PNG in the download folder.
//!
//! `native::capture_visible` takes it, a thread writes it, never over a file
//! that is there, and the window says where it went. Nothing else records it:
//! it is in no list and no history, in a private window too. The name is made
//! of the date and time alone, so nothing of the page is in it. Quitting waits
//! up to 2 s for a write under way (`flush_now`); one that takes longer is cut
//! off and leaves part of a file under its name.

use crate::app::{App, UserEvent};
use crate::i18n;
use crate::native::{self, LocalTime};
use crate::page_tools;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Names tried for one second's screenshots before giving up.
const NAME_TRIES: u32 = 100;

/// One end for each thread writing a screenshot: it closes when the thread is
/// done.
static WRITERS: Mutex<Vec<Receiver<()>>> = Mutex::new(Vec::new());

/// Saves what the active tab shows.
pub fn take(app: &mut App) {
    let folder = crate::settings::download_dir_in_effect(app).map(PathBuf::from);
    let Some(view) = app.shown_page() else {
        return page_tools::say(app, i18n::t("screenshot.not-a-page"));
    };
    let Some(folder) = folder else {
        log!("cannot save the screenshot: there is no download folder");
        return page_tools::say(app, i18n::t("screenshot.failed"));
    };
    let stem = stem(native::local_time());
    let (proxy, win) = (app.proxy().clone(), app.win_id());
    native::capture_visible(view, move |png| {
        let Some(png) = png else {
            let _ = proxy.send_event(UserEvent::Screenshot(win, None));
            return;
        };
        // The write is off the UI thread. The thread ends with its one file;
        // nothing of Taser's own is written there.
        let done = proxy.clone();
        let (written, writer) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new().name("xb-screenshot".into()).spawn(move || {
            let saved = save(&folder, &stem, &png).map_err(|e| log!("cannot save the screenshot: {e}")).ok();
            drop(written);
            let _ = done.send_event(UserEvent::Screenshot(win, saved));
        });
        if let Err(e) = spawned {
            log!("cannot save the screenshot: {e}");
            let _ = proxy.send_event(UserEvent::Screenshot(win, None));
            return;
        }
        let mut writers = WRITERS.lock().unwrap_or_else(PoisonError::into_inner);
        writers.retain(|w| w.try_recv() != Err(TryRecvError::Disconnected));
        writers.push(writer);
    });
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

/// Tells the user where the screenshot went, or that there is none.
pub fn on_saved(app: &mut App, saved: Option<PathBuf>) {
    let text = match saved.as_deref().and_then(|p| Some((p.file_name()?, p.parent()?))) {
        Some((name, folder)) => {
            i18n::tf("screenshot.saved", &[("name", &name.to_string_lossy()), ("folder", &folder.to_string_lossy())])
        }
        None => i18n::t("screenshot.failed").to_owned(),
    };
    page_tools::say(app, &text);
}

fn stem(t: LocalTime) -> String {
    format!("Taser {:04}-{:02}-{:02} {:02}.{:02}.{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// Writes `png` as `<stem>.png` in `folder`, or `<stem> (2).png` and so on. A
/// file that is there is never opened, and a half-written one is taken away.
fn save(folder: &Path, stem: &str, png: &[u8]) -> io::Result<PathBuf> {
    for n in 1..=NAME_TRIES {
        let name = if n == 1 { format!("{stem}.png") } else { format!("{stem} ({n}).png") };
        let path = folder.join(name);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = file.write_all(png).and_then(|()| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        return Ok(path);
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "every name for this second is taken"))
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
        let first = save(&dir, "shot", b"one").unwrap();
        let second = save(&dir, "shot", b"two").unwrap();
        assert_eq!(first, dir.join("shot.png"));
        assert_eq!(second, dir.join("shot (2).png"));
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        for n in 3..=NAME_TRIES {
            std::fs::write(dir.join(format!("shot ({n}).png")), b"old").unwrap();
        }
        assert_eq!(save(&dir, "shot", b"more").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(save(&dir.join("not there"), "shot", b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
