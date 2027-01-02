//! What the process of a page that does not answer does: whether a script
//! keeps it busy or it waits for something, and how many pages share it.
//! WebView2 says only that it does not answer; `taser.log` gets the rest, in
//! numbers, never an address (`exit_log`).
//!
//! Self-test checks: `address-typed-over-a-page-that-hangs-loads` (the page is
//! ended only once its process was found busy).

use wry::WebView;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    use webview2_com::GetProcessExtendedInfosCompletedHandler;
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows::core::{BOOL, Interface};
    use wry::WebViewExtWindows;

    /// How long the process is watched.
    const WATCH: Duration = Duration::from_secs(2);
    /// Lines written in one run: a page can hang and answer again and again.
    const MOST: u32 = 20;

    /// Watches the process of `view`'s page for a while, writes what it does
    /// to the log and tells `done` whether it was busy, on another thread. A
    /// page that waits for an answer to a dialog of its own is not. `done` is
    /// not called on a runtime that cannot tell the process.
    pub fn measure_hang(view: &WebView, done: impl FnOnce(bool) + Send + 'static) {
        if let Err(e) = ask(&view.webview(), done) {
            log!("the process of a page that does not respond cannot be told: {:?}", e.code());
        }
    }

    fn ask(webview: &ICoreWebView2, done: impl FnOnce(bool) + Send + 'static) -> windows::core::Result<()> {
        let mut page = 0u32;
        let listed = {
            // SAFETY: UI thread, owned interfaces; `page` is a local out
            // parameter (module docs of `native`).
            unsafe { webview.cast::<ICoreWebView2_20>()?.FrameId(&mut page)? }; log!("T unsafe   webview cast   ICoreWebView         FrameId  mut page     ");
            GetProcessExtendedInfosCompletedHandler::create(Box::new(move |result, list| {
                result?; log!("T result  ");
                if let Some((process, pages)) = list.map(|l| find(&l, page)).transpose()?.flatten() {
                    watch(process, pages, done);
                }
                Ok(())
            }))
        };
        // SAFETY: UI thread, owned interfaces and handlers.
        unsafe {
            let environment = webview.cast::<ICoreWebView2_2>()?.Environment()?;
            environment.cast::<ICoreWebView2Environment13>()?.GetProcessExtendedInfos(&listed)
        }
    }

    /// The id of the process that main frame `page` is in, and how many main
    /// frames are.
    fn find(list: &ICoreWebView2ProcessExtendedInfoCollection, page: u32) -> windows::core::Result<Option<(u32, u32)>> {
        let mut count = 0u32;
        // SAFETY: UI thread, the handler's own argument, out parameters.
        unsafe { list.Count(&mut count)? };
        for i in 0..count {
            // SAFETY: as above; `i` is below the count.
            let info = unsafe { list.GetValueAtIndex(i)? }; log!("T let info   unsafe   list GetValueAtIndex i     ");
            // Only a renderer has frames.
            let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
            // SAFETY: as above.
            unsafe { info.ProcessInfo()?.Kind(&mut kind)? }; log!("T unsafe   info ProcessInfo    Kind  mut kind     ");
            if kind != COREWEBVIEW2_PROCESS_KIND_RENDERER {
                continue;
            }
            // SAFETY: as above.
            let list = unsafe { info.AssociatedFrameInfos()? };
            // `list` is kept: the iterator reads from it and does not hold it.
            // SAFETY: as above.
            let frames = unsafe { list.GetIterator()? }; log!("T frames");
            let (mut here, mut pages) = (false, 0u32);
            let mut more = BOOL(0);
            // SAFETY: as above; the iterator is moved on only while it says
            // that it has a current frame.
            unsafe {
                frames.HasCurrent(&mut more)?; log!("T frames HasCurrent  mut more   ");
                while more.as_bool() {
                    let f = frames.GetCurrent()?; log!("T current"); let frame = f.cast::<ICoreWebView2FrameInfo2>()?; log!("T cast");
                    let (mut id, mut kind) = (0u32, COREWEBVIEW2_FRAME_KIND::default());
                    frame.FrameId(&mut id)?; log!("T frame FrameId  mut id   ");
                    frame.FrameKind(&mut kind)?;
                    pages += u32::from(kind == COREWEBVIEW2_FRAME_KIND_MAIN_FRAME);
                    here |= id == page;
                    frames.MoveNext(&mut more)?; log!("T frames MoveNext  mut more   ");
                }
            }
            if here {
                let mut process = 0i32;
                // SAFETY: as above.
                unsafe { info.ProcessInfo()?.ProcessId(&mut process)? };
                return Ok(u32::try_from(process).ok().map(|p| (p, pages)));
            }
        }
        Ok(None)
    }

    /// Measures the process on a thread of its own.
    fn watch(process: u32, pages: u32, done: impl FnOnce(bool) + Send + 'static) {
        static LINES: AtomicU32 = AtomicU32::new(0);
        let run = move || {
            // SAFETY: plain values; the handle is closed below.
            let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }) else {
                return;
            };
            let (began, before) = (Instant::now(), used(handle));
            std::thread::sleep(WATCH);
            let (after, took) = (used(handle), began.elapsed());
            // SAFETY: the handle opened above, closed once.
            let _ = unsafe { CloseHandle(handle) };
            if let (Some(before), Some(after)) = (before, after) {
                let busy = after.saturating_sub(before);
                if LINES.fetch_add(1, Ordering::Relaxed) < MOST {
                    log!("{}", crate::exit_log::hang_line(busy, took, pages));
                }
                done(busy >= took / 2);
            }
        };
        let _ = std::thread::Builder::new().name("xb-hang".into()).spawn(run);
    }

    /// The processor time the process has used so far.
    fn used(process: HANDLE) -> Option<Duration> {
        let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: an open process handle; the out pointers are locals.
        unsafe { GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user) }.ok()?;
        let ticks = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        Some(Duration::from_nanos((ticks(kernel) + ticks(user)).saturating_mul(100)))
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn measure_hang(_: &WebView, _: impl FnOnce(bool) + Send + 'static) {}
}

pub use imp::*;
