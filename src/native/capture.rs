//! What a webview shows, as a PNG in memory (`screenshot`), and this
//! computer's time for the file's name. Elsewhere (no WebView2) every
//! capture fails.
//!
//! Self-test checks: `screenshot-is-saved-as-a-png-in-the-download-folder`.

use wry::WebView;

/// A time of day as this computer's clock and time zone have it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::native::once;
    use webview2_com::CapturePreviewCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
    use windows::Win32::System::Com::{IStream, STREAM_SEEK_SET};
    use windows::Win32::System::SystemInformation::GetLocalTime;
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use wry::WebViewExtWindows;

    /// Largest PNG taken from a capture (a 4K window is well under it).
    const CAPTURE_MAX: usize = 64 * 1024 * 1024;

    pub fn local_time() -> LocalTime {
        // SAFETY: GetLocalTime takes nothing and returns a SYSTEMTIME by value.
        let t = unsafe { GetLocalTime() };
        LocalTime { year: t.wYear, month: t.wMonth, day: t.wDay, hour: t.wHour, minute: t.wMinute, second: t.wSecond }
    }

    /// Takes a PNG of the part of the page `view` shows. `done` gets its
    /// bytes, or `None` if it could not be taken; it is called at most once,
    /// on the UI thread, later.
    pub fn capture_visible(view: &WebView, done: impl FnOnce(Option<Vec<u8>>) + 'static) {
        let (cell, finish) = once(done);
        let fail = move |why: &dyn std::fmt::Display| {
            log!("cannot capture the page: {why}");
            if let Some(done) = cell.take() {
                done(None);
            }
        };
        // SAFETY: with no bytes given, it only makes an empty stream.
        let Some(stream) = (unsafe { SHCreateMemStream(None) }) else { return fail(&"no memory stream") };
        let written = stream.clone();
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
            finish(match result {
                Ok(()) => read_capped(&written, CAPTURE_MAX).filter(|png| !png.is_empty()),
                Err(e) => {
                    log!("cannot capture the page: {e}");
                    None
                }
            });
            Ok(())
        }));
        // SAFETY: UI thread, owned interfaces and handlers (module docs); the
        // handler holds its own reference to the stream until it has run.
        let started =
            unsafe { view.webview().CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &stream, &handler) };
        if let Err(e) = started {
            fail(&e);
        }
    }

    /// The whole stream from its start, or None if it is longer than `max`
    /// bytes (at most one byte more is ever read) or reading fails.
    pub(in crate::native) fn read_capped(stream: &IStream, max: usize) -> Option<Vec<u8>> {
        const CHUNK: usize = 64 * 1024;
        let mut buf = Vec::new();
        // SAFETY: UI thread, owned interfaces (module docs); the new-position
        // out parameter is left out.
        let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };
        loop {
            let total = buf.len();
            let room = CHUNK.min(max.saturating_add(1) - total);
            buf.resize(total + room, 0);
            let mut read = 0u32;
            // SAFETY: the pointer is to the last `room` bytes of `buf`, which
            // `room` (at most CHUNK, so a u32) does not exceed, and `read` is
            // a local u32.
            unsafe { stream.Read(buf[total..].as_mut_ptr().cast(), room as u32, Some(&mut read)) }.ok().ok()?;
            // A stream claiming more than it was given room for is broken.
            let read = usize::try_from(read).ok().filter(|n| *n <= room)?;
            buf.truncate(total + read);
            if buf.len() > max {
                return None;
            }
            if read == 0 {
                return Some(buf);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn local_time() -> LocalTime {
        LocalTime::default()
    }

    pub fn capture_visible(_: &WebView, done: impl FnOnce(Option<Vec<u8>>) + 'static) {
        done(None);
    }
}

#[cfg(windows)]
pub(in crate::native) use imp::read_capped;
pub use imp::{capture_visible, local_time};
