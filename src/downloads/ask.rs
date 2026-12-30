//! "Always ask where to save files": the questions waiting for the Save
//! dialog, one dialog at a time (design note `docs/v0.6-design.md`,
//! "Asking where to save a download").
//!
//! The downloads themselves wait in `native` (held at their start); here is
//! only which dialog comes next. Pure, so the order can be tested.

use super::list::offered_name;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// The most downloads that wait for their path at once. A page starts
/// downloads as it likes, so the ones past this are cancelled.
pub const MAX_ASKED: usize = 16;

/// The name offered when the proposed one is empty once cleaned.
const FALLBACK_NAME: &str = "download";

/// One download to ask about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The download's number (`Event::op`).
    pub id: u64,
    /// The tab's number (`Event::Started::view`).
    pub tab: u64,
    /// Where the dialog opens: the download folder. Empty when WebView2
    /// proposed no path.
    pub dir: PathBuf,
    /// The name filled in.
    pub name: String,
}

impl Question {
    /// From the path WebView2 proposes. The name comes from the server or the
    /// page, so it is made safe to offer (`offered_name`).
    pub fn new(id: u64, tab: u64, proposed: Option<&Path>) -> Question {
        let dir = proposed.and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
        let name = proposed.and_then(Path::file_name).map(|n| offered_name(&n.to_string_lossy())).unwrap_or_default();
        let name = if name.is_empty() { FALLBACK_NAME.to_string() } else { name };
        Question { id, tab, dir, name }
    }
}

/// What the event loop hears of a held download.
#[derive(Debug)]
pub enum SaveEvent {
    /// A download waits for its path.
    Asked(Question),
    /// The dialog for download `id` closed: the path picked, or None when the
    /// user cancelled (or it could not be shown).
    Chosen { id: u64, path: Option<PathBuf> },
}

/// The questions: the one whose dialog is open, and the ones after it.
#[derive(Debug, Default)]
pub struct Asks {
    open: Option<Question>,
    waiting: VecDeque<Question>,
}

impl Asks {
    /// Adds a question. `wanted` says which downloads still wait; the others
    /// (their tab is gone) are dropped, which keeps the line short.
    pub fn add(&mut self, q: Question, wanted: impl Fn(u64) -> bool) {
        self.waiting.retain(|w| wanted(w.id));
        self.waiting.push_back(q);
    }

    /// The question to open a dialog for now: none while one is open. An open
    /// one whose download no longer waits counts as closed: its dialog's
    /// window may be gone, and nothing says such a dialog ever answers.
    pub fn next(&mut self, wanted: impl Fn(u64) -> bool) -> Option<Question> {
        if self.open.as_ref().is_some_and(|q| wanted(q.id)) {
            return None;
        }
        self.open = None;
        while let Some(q) = self.waiting.pop_front() {
            if wanted(q.id) {
                self.open = Some(q.clone());
                return Some(q);
            }
        }
        None
    }

    /// Whether a question, open or waiting, is one `of` picks.
    pub fn any(&self, of: impl Fn(&Question) -> bool) -> bool {
        self.open.iter().chain(&self.waiting).any(of)
    }

    /// The dialog for download `id` closed: its question, unless that is not
    /// the one open.
    pub fn close(&mut self, id: u64) -> Option<Question> {
        if self.open.as_ref().is_some_and(|q| q.id == id) { self.open.take() } else { None }
    }

    /// How many are behind it (the self-test reads it).
    #[cfg(feature = "selftest")]
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// The question whose dialog is open (the self-test answers it).
    #[cfg(any(test, feature = "selftest"))]
    pub fn open(&self) -> Option<&Question> {
        self.open.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(id: u64) -> Question {
        Question::new(id, 1, Some(&Path::new("Downloads").join("a.txt")))
    }

    #[test]
    fn a_question_offers_the_cleaned_name_in_the_download_folder() {
        // Joined, not written out: `\` separates nothing on macOS (CI).
        let dir = Path::new("Users").join("x").join("Downloads");
        let asked = Question::new(3, 7, Some(&dir.join("a\u{202E}fdp.exe")));
        assert_eq!(asked.dir, dir);
        assert_eq!(asked.name, "a_fdp.exe");
        assert_eq!(Question::new(1, 1, None).name, FALLBACK_NAME);
        assert_eq!(Question::new(1, 1, Some(&dir.join(" "))).name, FALLBACK_NAME);
    }

    #[test]
    fn what_may_not_be_in_the_offered_name_is_replaced_not_taken_out() {
        let offered = |name: &str| Question::new(1, 1, Some(&Path::new("x").join(name))).name;
        assert_eq!(offered("x.l\u{3164}nk"), "x.l_nk");
        assert_eq!(offered("x.lnk\u{200B}"), "x.lnk_");
        assert_eq!(offered("CO\u{200D}N"), "CO_N");
        assert_eq!(offered("%USERPROFILE%.txt"), "_USERPROFILE_.txt");
        assert_eq!(offered(" CON "), "_CON");
        assert_eq!(offered("com1.txt"), "_com1.txt");
        assert_eq!(offered("Rapor 2026.pdf"), "Rapor 2026.pdf");
        let long = offered(&format!("NUL.{}.txt", "a".repeat(400)));
        assert!(long.starts_with("_NUL.") && long.ends_with(".txt") && long.chars().count() == 200, "{long}");
    }

    #[test]
    fn a_dialog_whose_download_is_gone_holds_up_no_other() {
        let mut asks = Asks::default();
        asks.add(q(1), |_| true);
        asks.add(q(2), |_| true);
        assert_eq!(asks.next(|_| true).map(|q| q.id), Some(1));
        assert_eq!(asks.next(|id| id != 1).map(|q| q.id), Some(2));
        assert_eq!(asks.close(1), None, "its late answer is nothing");
        assert_eq!(asks.open().map(|q| q.id), Some(2));
    }

    #[test]
    fn one_dialog_at_a_time_in_the_order_the_downloads_started() {
        let mut asks = Asks::default();
        for id in 1..=3 {
            asks.add(q(id), |_| true);
        }
        assert_eq!(asks.next(|_| true).map(|q| q.id), Some(1));
        assert_eq!(asks.next(|_| true), None, "one is open");
        assert_eq!(asks.close(2), None, "not the open one");
        assert_eq!(asks.close(1).map(|q| q.id), Some(1));
        assert_eq!(asks.next(|_| true).map(|q| q.id), Some(2));
    }

    #[test]
    fn a_download_that_no_longer_waits_gets_no_dialog() {
        let mut asks = Asks::default();
        asks.add(q(1), |_| true);
        asks.add(q(2), |_| true);
        assert_eq!(asks.next(|id| id == 2).map(|q| q.id), Some(2));
        assert_eq!(asks.open().map(|q| q.id), Some(2));
        asks.add(q(3), |_| true);
        asks.add(q(4), |id| id != 3);
        assert_eq!(asks.close(2).map(|q| q.id), Some(2));
        assert_eq!(asks.next(|_| true).map(|q| q.id), Some(4));
    }
}
