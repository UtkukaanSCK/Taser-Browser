//! What `taser.log` says when a process ends: one of WebView2's (a crash, a
//! hang) or Taser's own. Every line is made of numbers and fixed words, never
//! an address, a title or a host.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// A webview of Taser, as a line names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Webview {
    Tab,
    Reader,
    Strip,
    Overlay,
    Popup,
}

impl Webview {
    fn name(self) -> &'static str {
        match self {
            Webview::Tab => "a tab",
            Webview::Reader => "a reader view",
            Webview::Strip => "a window's strip",
            Webview::Overlay => "a window's overlay",
            Webview::Popup => "an extension's popup",
        }
    }
}

/// The WebView2 process a failure is reported for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Process {
    /// The one every webview shares.
    Browser,
    /// The one that draws every webview.
    Gpu,
    /// The one behind a webview's page.
    Renderer(Webview),
    /// A renderer that does not respond; it is still running.
    Hung(Webview),
}

/// What WebView2 says of a failure.
#[derive(Clone, Copy, Debug)]
pub struct Cause {
    pub reason: &'static str,
    pub code: i32,
}

/// GPU reports closer together than this to the last one are of the same
/// exit: WebView2 tells every webview of it. Several real exits within it are
/// so logged as one line too.
const GPU_EXIT_SAME: Duration = Duration::from_secs(2);

/// Lines of one `Process` (the GPU's exits, the exits or the hangs of one
/// sort of webview) written within `PERIOD`, so that a page that keeps
/// crashing cannot push everything else out of the log. A sort has its own
/// count: what web pages do does not silence Taser's own webviews.
const LINES: u32 = 10;
const PERIOD: Duration = Duration::from_secs(600);

#[derive(Default)]
struct Budget {
    /// When the running `PERIOD` began.
    since: Option<Instant>,
    written: u32,
    left_out: u32,
}

impl Budget {
    /// None if a line at `now` is not to be written, else what to add to it.
    fn take(&mut self, now: Instant) -> Option<String> {
        if self.since.is_none_or(|t| now.saturating_duration_since(t) >= PERIOD) {
            self.since = Some(now);
            self.written = 0;
        }
        if self.written >= LINES {
            self.left_out = self.left_out.saturating_add(1);
            return None;
        }
        self.written += 1;
        let mut note = match std::mem::take(&mut self.left_out) {
            0 => String::new(),
            n => format!("; left out before this one: {n}"),
        };
        if self.written == LINES {
            note.push_str("; further ones are not logged for a while");
        }
        Some(note)
    }
}

/// The line on the process of a page that does not respond: it used `busy` of
/// processor time in the last `of`, and `pages` pages are in it. Near all of
/// the time: a script of the page (or of an extension in it) does not end.
/// Near none: it waits for something outside it.
pub fn hang_line(busy: Duration, of: Duration, pages: u32) -> String {
    format!(
        "that page's process was busy for {:.1} of {:.1} seconds; pages in it: {pages}",
        busy.as_secs_f64(),
        of.as_secs_f64()
    )
}

/// What has been written of WebView2's failures so far.
#[derive(Default)]
pub struct ExitLog {
    browser_logged: bool,
    gpu_reported: Option<Instant>,
    budgets: HashMap<Process, Budget>,
}

impl ExitLog {
    /// The line for a failure reported at `now`; None if it is not to be
    /// written. `cause` is None where the runtime does not give one.
    pub fn line(&mut self, process: Process, cause: Option<Cause>, now: Instant) -> Option<String> {
        let note = match process {
            // Every webview reports the one exit, and Taser ends with it.
            Process::Browser => {
                if std::mem::replace(&mut self.browser_logged, true) {
                    return None;
                }
                String::new()
            }
            Process::Gpu => {
                if self.gpu_reported.is_some_and(|t| now.saturating_duration_since(t) < GPU_EXIT_SAME) {
                    return None;
                }
                self.gpu_reported = Some(now);
                self.budgets.entry(process).or_default().take(now)?
            }
            Process::Renderer(_) | Process::Hung(_) => self.budgets.entry(process).or_default().take(now)?,
        };
        // The exit code in hex as well, where an NTSTATUS (`0xc0000005`) is
        // recognisable.
        let cause = cause.map_or_else(String::new, |Cause { reason, code }| {
            format!(" ({reason}, exit code {code} = {:#x})", code as u32)
        });
        Some(match process {
            Process::Browser => format!("the WebView2 browser process exited{cause}"),
            Process::Gpu => format!("the WebView2 GPU process exited{cause}; WebView2 starts it again{note}"),
            Process::Renderer(w) => format!("the WebView2 renderer process of {} exited{cause}{note}", w.name()),
            Process::Hung(w) => {
                format!("the WebView2 renderer process of {} does not respond{cause}{note}", w.name())
            }
        })
    }
}

/// Why the app must quit with an error dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fatal {
    /// The WebView2 browser process exited under us.
    BrowserDied,
    /// The strip of the only window keeps failing.
    UiFailed,
}

impl Fatal {
    /// The key of the dialog's text, which the log writes in its place.
    pub fn key(self) -> &'static str {
        match self {
            Fatal::BrowserDied => "fatal.browser-died",
            Fatal::UiFailed => "fatal.ui-failed",
        }
    }

    /// The dialog's text.
    pub fn text(self) -> &'static str {
        match self {
            Fatal::BrowserDied => crate::i18n::t("fatal.browser-died"),
            Fatal::UiFailed => crate::i18n::t("fatal.ui-failed"),
        }
    }
}

/// How a run of Taser ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Taser quit.
    Quit,
    /// The event loop ended without Taser quitting: Windows asked for it (a
    /// sign-out, a shutdown, an installer's Restart Manager).
    ByWindows,
    /// A second start gave its address to the running Taser.
    HandedOver,
    /// An error ended it; the key is that of the dialog's text (`i18n`).
    Failed(&'static str),
}

fn end_line(end: End, pid: u32) -> String {
    let how = match end {
        End::Quit => String::new(),
        End::ByWindows => ": Windows closed it".to_string(),
        End::HandedOver => ": handed over to the running Taser".to_string(),
        End::Failed(key) => format!(" on an error: {key}"),
    };
    format!("Taser ended (pid {pid}){how}")
}

/// Writes the last line of this run. A `started` line with no such line after
/// it (for the same pid) is a run that was cut off.
pub fn ended(end: End) {
    log!("{}", end_line(end, std::process::id()));
}

#[cfg(test)]
mod tests {
    use super::*;

    const CRASH: Cause = Cause { reason: "crashed", code: -1_073_741_819 };

    #[test]
    fn the_line_on_a_page_that_hangs_has_only_numbers() {
        assert_eq!(
            hang_line(Duration::from_millis(1960), Duration::from_millis(2004), 2),
            "that page's process was busy for 2.0 of 2.0 seconds; pages in it: 2"
        );
    }

    #[test]
    fn one_browser_exit_reported_by_every_webview_is_logged_once() {
        let mut log = ExitLog::default();
        let t = Instant::now();
        assert_eq!(
            log.line(Process::Browser, Some(CRASH), t).as_deref(),
            Some("the WebView2 browser process exited (crashed, exit code -1073741819 = 0xc0000005)")
        );
        assert_eq!(log.line(Process::Browser, Some(CRASH), t), None);
        // However late the last webview hears of it.
        assert_eq!(log.line(Process::Browser, None, t + PERIOD * 2), None);
    }

    #[test]
    fn one_gpu_exit_reported_by_every_webview_is_logged_once() {
        let mut log = ExitLog::default();
        let t = Instant::now();
        assert_eq!(
            log.line(Process::Gpu, None, t).as_deref(),
            Some("the WebView2 GPU process exited; WebView2 starts it again"),
            "the first one is logged"
        );
        assert_eq!(log.line(Process::Gpu, None, t), None, "the same exit from the next webview");
        assert_eq!(log.line(Process::Gpu, None, t + GPU_EXIT_SAME / 2), None);
        assert!(log.line(Process::Gpu, None, t + GPU_EXIT_SAME).is_some(), "a later exit is a new one");
    }

    #[test]
    fn a_page_that_keeps_crashing_gets_a_bounded_number_of_lines() {
        let mut log = ExitLog::default();
        let t = Instant::now();
        let tab = Process::Renderer(Webview::Tab);
        let written: Vec<String> = (0..1000).filter_map(|_| log.line(tab, None, t)).collect();
        assert_eq!(written.len(), LINES as usize);
        assert_eq!(written[0], "the WebView2 renderer process of a tab exited");
        assert!(written[written.len() - 1].ends_with("; further ones are not logged for a while"), "{written:?}");
        assert_eq!(log.line(tab, None, t + PERIOD / 2), None, "the period counts from its first line");
        // Other sorts are not silenced by it.
        for other in [Process::Hung(Webview::Tab), Process::Renderer(Webview::Strip), Process::Gpu, Process::Browser] {
            assert!(log.line(other, None, t).is_some(), "{other:?}");
        }
        assert_eq!(
            log.line(tab, None, t + PERIOD).as_deref(),
            Some("the WebView2 renderer process of a tab exited; left out before this one: 991")
        );
        assert_eq!(log.line(tab, None, t + PERIOD).as_deref(), Some("the WebView2 renderer process of a tab exited"));
    }

    #[test]
    fn a_gpu_process_that_keeps_restarting_is_bounded_too() {
        let mut log = ExitLog::default();
        let t = Instant::now();
        let written = (0..100).filter_map(|n| log.line(Process::Gpu, None, t + GPU_EXIT_SAME * n)).count();
        assert_eq!(written, LINES as usize);
    }

    #[test]
    fn a_hung_renderer_names_its_webview() {
        let mut log = ExitLog::default();
        let cause = Cause { reason: "unresponsive", code: 259 };
        assert_eq!(
            log.line(Process::Hung(Webview::Overlay), Some(cause), Instant::now()).as_deref(),
            Some(
                "the WebView2 renderer process of a window's overlay does not respond (unresponsive, exit code 259 = 0x103)"
            )
        );
    }

    #[test]
    fn each_way_of_ending_has_its_line() {
        assert_eq!(end_line(End::Quit, 7), "Taser ended (pid 7)");
        assert_eq!(end_line(End::ByWindows, 7), "Taser ended (pid 7): Windows closed it");
        assert_eq!(end_line(End::HandedOver, 7), "Taser ended (pid 7): handed over to the running Taser");
        assert_eq!(
            end_line(End::Failed("fatal.browser-died"), 7),
            "Taser ended (pid 7) on an error: fatal.browser-died"
        );
    }
}
