//! The wizard's state and what each command from its page does to it. Pure
//! (no windows, no files), so every step of the flow is tested here.
//!
//! Pages: Welcome → Engine → Look (on startup, appearance) → Privacy
//! (tracker blocking, uBlock Origin Lite on first start, a link to the
//! privacy section of the docs) → Import (only when another browser is
//! found) → Shortcuts (desktop, Start menu, default-browser listing) →
//! Installing → Done or Failed. Back goes one page back; nothing is written
//! before Install.

use crate::browsers::Browser;
use crate::choices::{self, APPEARANCES, Choices, ENGINES, STARTUPS, TRACKINGS};
use crate::install::{Failure, Note};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Page {
    Welcome,
    Engine,
    Look,
    Privacy,
    Import,
    Shortcuts,
    Installing,
    Done,
    Failed,
}

/// The pages with questions, in order (the wizard's "Step n of m").
const QUESTIONS: [Page; 5] = [Page::Welcome, Page::Engine, Page::Look, Page::Privacy, Page::Shortcuts];
/// The same with the import page, asked when another browser is found.
const WITH_IMPORT: [Page; 6] = [Page::Welcome, Page::Engine, Page::Look, Page::Privacy, Page::Import, Page::Shortcuts];

/// What the page asks for. A closed set: anything else parses to None.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// The page has loaded and wants its first view.
    Ready,
    Next,
    Back,
    Cancel,
    Install,
    /// Close after Done (or Failed), starting Taser if asked.
    Finish,
    /// Open Windows' Default apps page at Taser (on Done).
    DefaultApps,
    /// Open the privacy section of Taser's docs in the browser (on Privacy).
    PrivacyDoc,
    Engine(&'static str),
    Startup(&'static str),
    Appearance(&'static str),
    Tracking(&'static str),
    Ublock(bool),
    Desktop(bool),
    StartMenu(bool),
    Register(bool),
    Launch(bool),
    /// None is "Don't import".
    Import(Option<Browser>),
    ImportBookmarks(bool),
    ImportHistory(bool),
    ImportExtensions(bool),
}

/// The longest command the page sends ("import-extensions:1" is 19).
const MAX_CMD: usize = 64;

impl Cmd {
    pub fn parse(s: &str) -> Option<Self> {
        if s.len() > MAX_CMD {
            return None;
        }
        let (name, arg) = match s.split_once(':') {
            Some((n, a)) => (n, Some(a)),
            None => (s, None),
        };
        let flag = |a: Option<&str>| match a {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => None,
        };
        Some(match (name, arg) {
            ("ready", None) => Cmd::Ready,
            ("next", None) => Cmd::Next,
            ("back", None) => Cmd::Back,
            ("cancel", None) => Cmd::Cancel,
            ("install", None) => Cmd::Install,
            ("finish", None) => Cmd::Finish,
            ("default-apps", None) => Cmd::DefaultApps,
            ("privacy-doc", None) => Cmd::PrivacyDoc,
            ("engine", Some(a)) => Cmd::Engine(choices::pick(&ENGINES, a)?),
            ("startup", Some(a)) => Cmd::Startup(choices::pick(&STARTUPS, a)?),
            ("appearance", Some(a)) => Cmd::Appearance(choices::pick(&APPEARANCES, a)?),
            ("tracking", Some(a)) => Cmd::Tracking(choices::pick(&TRACKINGS, a)?),
            ("ublock", a) => Cmd::Ublock(flag(a)?),
            ("desktop", a) => Cmd::Desktop(flag(a)?),
            ("start-menu", a) => Cmd::StartMenu(flag(a)?),
            ("register", a) => Cmd::Register(flag(a)?),
            ("launch", a) => Cmd::Launch(flag(a)?),
            ("import", Some("none")) => Cmd::Import(None),
            ("import", Some(a)) => Cmd::Import(Some(Browser::from_id(a)?)),
            ("import-bookmarks", a) => Cmd::ImportBookmarks(flag(a)?),
            ("import-history", a) => Cmd::ImportHistory(flag(a)?),
            ("import-extensions", a) => Cmd::ImportExtensions(flag(a)?),
            _ => return None,
        })
    }
}

/// What the wizard must do after a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Nothing changed that the page needs.
    None,
    /// Send the page the new view.
    Redraw,
    /// Start installing with these answers (the page is on Installing).
    StartInstall(Choices),
    /// Close the window, nothing installed.
    Close,
    /// Close the window after an install; start Taser if `launch`.
    Finish {
        launch: bool,
    },
    OpenDefaultApps,
    /// Open `wizard::PRIVACY_DOC` in the default browser.
    OpenPrivacyDoc,
}

#[derive(Debug, Clone)]
pub struct Wizard {
    pub page: Page,
    pub choices: Choices,
    /// Start Taser when Done is closed.
    pub launch: bool,
    /// A Taser is installed already: this is an update.
    pub upgrade: bool,
    /// Steps of the install done so far (0..=install::STEPS).
    pub progress: usize,
    pub failure: Option<Failure>,
    /// What a finished install could not do (shown on Done).
    pub notes: Vec<Note>,
    /// The browsers found on this computer; empty, the import page is left
    /// out.
    browsers: Vec<Browser>,
}

/// What the page draws: everything it shows comes from here.
#[derive(Serialize)]
pub struct View<'a> {
    page: Page,
    /// "Step `step` of `steps`" on the question pages, else 0.
    step: usize,
    steps: usize,
    choices: &'a Choices,
    launch: bool,
    upgrade: bool,
    dir: &'a str,
    version: &'a str,
    progress: usize,
    progress_steps: usize,
    failure: Option<&'a Failure>,
    notes: &'a [Note],
    browsers: &'a [Browser],
}

impl Wizard {
    pub fn new(choices: Choices, upgrade: bool) -> Self {
        Self {
            page: Page::Welcome,
            choices,
            launch: true,
            upgrade,
            progress: 0,
            failure: None,
            notes: Vec::new(),
            browsers: Vec::new(),
        }
    }

    /// With the browsers that can be imported from.
    pub fn with_browsers(mut self, browsers: Vec<Browser>) -> Self {
        // With none there is no question, and so no answer to write.
        self.choices.import_asked = !browsers.is_empty();
        self.browsers = browsers;
        self
    }

    fn questions(&self) -> &'static [Page] {
        if self.browsers.is_empty() { &QUESTIONS } else { &WITH_IMPORT }
    }

    pub fn view<'a>(&'a self, dir: &'a str, version: &'a str) -> View<'a> {
        let questions = self.questions();
        let step = questions.iter().position(|p| *p == self.page).map_or(0, |i| i + 1);
        View {
            page: self.page,
            step,
            steps: questions.len(),
            choices: &self.choices,
            launch: self.launch,
            upgrade: self.upgrade,
            dir,
            version,
            progress: self.progress,
            progress_steps: crate::install::STEPS,
            failure: self.failure.as_ref(),
            notes: &self.notes,
            browsers: &self.browsers,
        }
    }

    /// Applies a command from the page. Commands that do not fit the page
    /// (an answer while installing, Finish before the end) do nothing.
    pub fn apply(&mut self, cmd: Cmd) -> Effect {
        let questions = self.questions();
        let at = questions.iter().position(|p| *p == self.page);
        let done = matches!(self.page, Page::Done | Page::Failed);
        match cmd {
            Cmd::Ready => return Effect::Redraw,
            Cmd::Next => match at {
                Some(i) if i + 1 < questions.len() => self.page = questions[i + 1],
                _ => return Effect::None,
            },
            Cmd::Back => match at {
                Some(i) if i > 0 => self.page = questions[i - 1],
                // After a failure: back to the last question, to try again.
                None if self.page == Page::Failed => self.page = Page::Shortcuts,
                _ => return Effect::None,
            },
            Cmd::Cancel if self.page != Page::Installing && !done => return Effect::Close,
            Cmd::Install if at.is_some() => {
                self.page = Page::Installing;
                self.progress = 0;
                self.failure = None;
                self.notes.clear();
                return Effect::StartInstall(self.choices.clone());
            }
            Cmd::Finish if done => {
                return Effect::Finish { launch: self.page == Page::Done && self.launch };
            }
            Cmd::DefaultApps if self.page == Page::Done && self.choices.register => {
                return Effect::OpenDefaultApps;
            }
            Cmd::PrivacyDoc if self.page == Page::Privacy => return Effect::OpenPrivacyDoc,
            Cmd::Launch(on) if self.page == Page::Done => self.launch = on,
            Cmd::Engine(v) if self.page == Page::Engine => self.choices.engine = v,
            Cmd::Startup(v) if self.page == Page::Look => self.choices.startup = v,
            Cmd::Appearance(v) if self.page == Page::Look => self.choices.appearance = v,
            Cmd::Tracking(v) if self.page == Page::Privacy => self.choices.tracking = v,
            Cmd::Ublock(on) if self.page == Page::Privacy => self.choices.ublock = on,
            Cmd::Desktop(on) if self.page == Page::Shortcuts => self.choices.desktop = on,
            Cmd::StartMenu(on) if self.page == Page::Shortcuts => self.choices.start_menu = on,
            Cmd::Register(on) if self.page == Page::Shortcuts => self.choices.register = on,
            Cmd::Import(from) if self.page == Page::Import && from.is_none_or(|b| self.browsers.contains(&b)) => {
                self.choices.set_import(from)
            }
            // The boxes count only once a browser is picked.
            Cmd::ImportBookmarks(on) if self.importing() => self.choices.import_bookmarks = on,
            Cmd::ImportHistory(on) if self.importing() => self.choices.import_history = on,
            Cmd::ImportExtensions(on) if self.importing() => self.choices.import_extensions = on,
            _ => return Effect::None,
        }
        Effect::Redraw
    }

    /// On the import page with a browser picked.
    fn importing(&self) -> bool {
        self.page == Page::Import && self.choices.import.is_some()
    }

    /// The install got to `step`.
    pub fn progressed(&mut self, step: usize) {
        if self.page == Page::Installing {
            self.progress = step.min(crate::install::STEPS);
        }
    }

    /// The install ended.
    pub fn finished(&mut self, result: Result<Vec<Note>, Failure>) {
        if self.page != Page::Installing {
            return;
        }
        match result {
            Ok(notes) => {
                self.notes = notes;
                self.progress = crate::install::STEPS;
                self.page = Page::Done;
            }
            Err(f) => {
                self.failure = Some(f);
                self.page = Page::Failed;
            }
        }
    }

    /// Whether closing the window now may go ahead (not while installing).
    pub fn may_close(&self) -> bool {
        self.page != Page::Installing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wizard() -> Wizard {
        Wizard::new(Choices::default(), false)
    }

    #[test]
    fn commands_parse_and_junk_does_not() {
        assert_eq!(Cmd::parse("ready"), Some(Cmd::Ready));
        assert_eq!(Cmd::parse("engine:google"), Some(Cmd::Engine("google")));
        assert_eq!(Cmd::parse("startup:blank"), Some(Cmd::Startup("blank")));
        assert_eq!(Cmd::parse("appearance:dark"), Some(Cmd::Appearance("dark")));
        assert_eq!(Cmd::parse("tracking:strict"), Some(Cmd::Tracking("strict")));
        assert_eq!(Cmd::parse("desktop:0"), Some(Cmd::Desktop(false)));
        assert_eq!(Cmd::parse("start-menu:1"), Some(Cmd::StartMenu(true)));
        assert_eq!(Cmd::parse("register:0"), Some(Cmd::Register(false)));
        assert_eq!(Cmd::parse("launch:0"), Some(Cmd::Launch(false)));
        assert_eq!(Cmd::parse("default-apps"), Some(Cmd::DefaultApps));
        assert_eq!(Cmd::parse("ublock:0"), Some(Cmd::Ublock(false)));
        assert_eq!(Cmd::parse("ublock:1"), Some(Cmd::Ublock(true)));
        assert_eq!(Cmd::parse("privacy-doc"), Some(Cmd::PrivacyDoc));
        for junk in [
            "",
            "engine",
            "engine:",
            "engine:yahoo",
            "engine:Google",
            "startup:home", // read from a file, never offered
            "desktop",
            "desktop:2",
            "desktop:true",
            "ublock",
            "ublock:",
            "ublock:no",
            "ublock:01",
            "privacy-doc:1",
            "privacy-doc:https://example.com/",
            "next:1",
            "install:now",
            "unknown",
            "READY",
            &format!("engine:{}", "g".repeat(80)),
        ] {
            assert_eq!(Cmd::parse(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn next_and_back_walk_the_questions() {
        let mut w = wizard();
        assert_eq!(w.apply(Cmd::Back), Effect::None);
        for page in [Page::Engine, Page::Look, Page::Privacy, Page::Shortcuts] {
            assert_eq!(w.apply(Cmd::Next), Effect::Redraw);
            assert_eq!(w.page, page);
        }
        assert_eq!(w.apply(Cmd::Next), Effect::None, "the last question has Install, not Next");
        assert_eq!(w.apply(Cmd::Back), Effect::Redraw);
        assert_eq!(w.page, Page::Privacy);
    }

    #[test]
    fn answers_count_only_on_their_own_page() {
        let mut w = wizard();
        assert_eq!(w.apply(Cmd::Engine("google")), Effect::None);
        w.apply(Cmd::Next);
        assert_eq!(w.apply(Cmd::Engine("google")), Effect::Redraw);
        assert_eq!(w.apply(Cmd::Tracking("strict")), Effect::None);
        w.apply(Cmd::Next);
        w.apply(Cmd::Startup("blank"));
        w.apply(Cmd::Appearance("dark"));
        w.apply(Cmd::Next);
        w.apply(Cmd::Tracking("strict"));
        assert_eq!(w.apply(Cmd::Ublock(false)), Effect::Redraw);
        w.apply(Cmd::Next);
        assert_eq!(w.apply(Cmd::Ublock(true)), Effect::None, "only on the privacy page");
        w.apply(Cmd::Desktop(false));
        w.apply(Cmd::Register(false));
        let want = Choices {
            engine: "google",
            startup: "blank",
            appearance: "dark",
            tracking: "strict",
            ublock: false,
            desktop: false,
            start_menu: true,
            register: false,
            ..Choices::default()
        };
        assert_eq!(w.apply(Cmd::Install), Effect::StartInstall(want));
        assert_eq!(w.page, Page::Installing);
    }

    #[test]
    fn the_import_page_is_asked_only_when_a_browser_is_found() {
        let mut w = wizard().with_browsers(vec![Browser::Edge]);
        let v = serde_json::to_value(w.view("C:\\x", "1.0")).unwrap();
        assert_eq!(v["steps"], 6);
        assert_eq!(v["browsers"], serde_json::json!(["edge"]));
        assert!(v["choices"]["import"].is_null(), "Don't import is the default");
        assert!(w.choices.import_asked, "the default is an answer too");
        assert!(!wizard().with_browsers(Vec::new()).choices.import_asked);
        for page in [Page::Engine, Page::Look, Page::Privacy, Page::Import] {
            assert_eq!(w.apply(Cmd::Next), Effect::Redraw);
            assert_eq!(w.page, page);
        }
        assert_eq!(w.apply(Cmd::ImportHistory(true)), Effect::None, "no browser picked yet");
        assert_eq!(w.apply(Cmd::Import(Some(Browser::Chrome))), Effect::None, "not one that was found");
        assert_eq!(w.apply(Cmd::Import(Some(Browser::Edge))), Effect::Redraw);
        assert_eq!(w.apply(Cmd::ImportHistory(false)), Effect::Redraw);
        assert!(w.choices.import_bookmarks && !w.choices.import_history && w.choices.import_extensions);
        assert_eq!(serde_json::to_value(w.view("C:\\x", "1.0")).unwrap()["choices"]["import"], "edge");
        w.apply(Cmd::Next);
        assert_eq!(w.page, Page::Shortcuts);
        assert_eq!(w.apply(Cmd::Import(None)), Effect::None, "only on the import page");
        w.apply(Cmd::Back);
        assert_eq!(w.page, Page::Import);
        assert_eq!(w.apply(Cmd::Import(None)), Effect::Redraw);
        assert_eq!(w.choices.import, None);
    }

    #[test]
    fn import_commands_parse_and_junk_does_not() {
        assert_eq!(Cmd::parse("import:none"), Some(Cmd::Import(None)));
        assert_eq!(Cmd::parse("import:brave"), Some(Cmd::Import(Some(Browser::Brave))));
        assert_eq!(Cmd::parse("import-bookmarks:1"), Some(Cmd::ImportBookmarks(true)));
        assert_eq!(Cmd::parse("import-history:0"), Some(Cmd::ImportHistory(false)));
        assert_eq!(Cmd::parse("import-extensions:1"), Some(Cmd::ImportExtensions(true)));
        for junk in [
            "import",
            "import:",
            "import:firefox",
            "import:Chrome",
            "import:..",
            "import-history",
            "import-history:yes",
        ] {
            assert_eq!(Cmd::parse(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn installing_ignores_everything_but_the_result() {
        let mut w = wizard();
        w.apply(Cmd::Install);
        for cmd in [Cmd::Cancel, Cmd::Back, Cmd::Next, Cmd::Install, Cmd::Finish, Cmd::Engine("bing")] {
            assert_eq!(w.apply(cmd.clone()), Effect::None, "{cmd:?}");
        }
        assert!(!w.may_close());
        w.progressed(2);
        assert_eq!(w.progress, 2);
        w.finished(Ok(vec![Note::SettingsKept("newer")]));
        assert_eq!(w.notes, vec![Note::SettingsKept("newer")]);
        assert_eq!(w.page, Page::Done);
        assert!(w.may_close());
        assert_eq!(w.apply(Cmd::Cancel), Effect::None);
        assert_eq!(w.apply(Cmd::DefaultApps), Effect::OpenDefaultApps);
        assert_eq!(w.apply(Cmd::Launch(false)), Effect::Redraw);
        assert_eq!(w.apply(Cmd::Finish), Effect::Finish { launch: false });
    }

    #[test]
    fn a_failure_is_shown_and_never_launches() {
        let mut w = wizard();
        w.apply(Cmd::Install);
        w.finished(Err(Failure::Running));
        assert_eq!(w.page, Page::Failed);
        assert_eq!(w.failure, Some(Failure::Running));
        assert_eq!(w.apply(Cmd::Launch(true)), Effect::None);
        assert_eq!(w.apply(Cmd::DefaultApps), Effect::None);
        assert_eq!(w.apply(Cmd::Finish), Effect::Finish { launch: false });
        assert_eq!(w.apply(Cmd::Back), Effect::Redraw, "back, to try again");
        assert_eq!(w.page, Page::Shortcuts);
        assert!(matches!(w.apply(Cmd::Install), Effect::StartInstall(_)));
        assert_eq!(w.failure, None);
    }

    #[test]
    fn default_apps_only_when_registered() {
        let mut w = wizard();
        w.choices.register = false;
        w.apply(Cmd::Install);
        w.finished(Ok(Vec::new()));
        assert_eq!(w.apply(Cmd::DefaultApps), Effect::None);
    }

    #[test]
    fn the_privacy_link_opens_from_the_privacy_page_only() {
        let mut w = wizard();
        assert_eq!(w.apply(Cmd::PrivacyDoc), Effect::None);
        while w.page != Page::Privacy {
            w.apply(Cmd::Next);
        }
        assert_eq!(w.apply(Cmd::PrivacyDoc), Effect::OpenPrivacyDoc);
        assert_eq!(w.page, Page::Privacy, "the wizard stays where it is");
        w.apply(Cmd::Install);
        assert_eq!(w.apply(Cmd::PrivacyDoc), Effect::None, "not while installing");
    }

    #[test]
    fn cancel_closes_before_installing() {
        let mut w = wizard();
        assert_eq!(w.apply(Cmd::Cancel), Effect::Close);
        w.apply(Cmd::Next);
        assert_eq!(w.apply(Cmd::Cancel), Effect::Close);
    }

    #[test]
    fn the_view_numbers_the_questions() {
        let mut w = wizard();
        let v = serde_json::to_value(w.view("C:\\x", "1.0")).unwrap();
        assert_eq!((v["page"].as_str(), v["step"].as_u64(), v["steps"].as_u64()), (Some("welcome"), Some(1), Some(5)));
        assert_eq!(v["choices"]["engine"], "duckduckgo");
        assert_eq!(v["choices"]["start_menu"], true);
        assert_eq!(v["choices"]["ublock"], true);
        assert!(v["failure"].is_null());
        w.apply(Cmd::Install);
        w.finished(Err(Failure::Files("C:\\x: denied".into())));
        let v = serde_json::to_value(w.view("C:\\x", "1.0")).unwrap();
        assert_eq!(v["page"], "failed");
        assert_eq!(v["step"], 0);
        assert_eq!(v["failure"], serde_json::json!({"code": "files", "detail": "C:\\x: denied"}));
        w.failure = Some(Failure::Running);
        let v = serde_json::to_value(w.view("C:\\x", "1.0")).unwrap();
        assert_eq!(v["failure"], serde_json::json!({"code": "running"}));
    }
}
