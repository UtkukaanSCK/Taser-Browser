//! The command line: a closed set. Anything else is refused (exit code 2).
//!
//! - (nothing): the wizard; run as `uninstall.exe`, the uninstaller.
//! - `--quiet [--engine=ID]`: install with no window, keeping the answers
//!   an existing settings.json holds (defaults otherwise), with that search
//!   engine if one is given. Exit code 0 when installed.
//! - `--uninstall [--quiet] [--delete-data]`: remove Taser; quiet asks
//!   nothing and keeps the profile unless `--delete-data` is given.
//!   Run as `uninstall.exe`, `--uninstall` may be left out: that file never
//!   installs.

use crate::choices::{self, ENGINES};

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Wizard,
    /// The search engine the command line names, if any.
    QuietInstall { engine: Option<&'static str> },
    Uninstall { quiet: bool, delete_data: bool },
}

/// More than this many arguments is not a command line setup writes.
const MAX_ARGS: usize = 4;

/// `args` without the program name; `uninstaller`: this exe's file name is
/// `uninstall.exe`.
pub fn parse<I, S>(args: I, uninstaller: bool) -> Option<Mode>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<S> = args.into_iter().take(MAX_ARGS + 1).collect();
    if args.len() > MAX_ARGS {
        return None;
    }
    let (mut quiet, mut uninstall, mut delete_data, mut engine) = (false, false, false, None);
    for arg in &args {
        match arg.as_ref() {
            "--quiet" if !quiet => quiet = true,
            "--uninstall" if !uninstall => uninstall = true,
            "--delete-data" if !delete_data => delete_data = true,
            a => {
                let id = a.strip_prefix("--engine=")?;
                if engine.is_some() {
                    return None;
                }
                engine = Some(choices::pick(&ENGINES, id)?);
            }
        }
    }
    match (uninstall, quiet, engine) {
        (_, _, None) if uninstall || uninstaller => Some(Mode::Uninstall { quiet, delete_data }),
        (false, true, engine) if !delete_data && !uninstaller => Some(Mode::QuietInstall { engine }),
        (false, false, None) if !delete_data && !uninstaller => Some(Mode::Wizard),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Option<Mode> {
        parse(args.iter().copied(), false)
    }

    #[test]
    fn the_known_forms_parse() {
        assert_eq!(p(&[]), Some(Mode::Wizard));
        assert_eq!(parse::<_, &str>([], true), Some(Mode::Uninstall { quiet: false, delete_data: false }));
        assert_eq!(p(&["--quiet"]), Some(Mode::QuietInstall { engine: None }));
        let google = Some(Mode::QuietInstall { engine: Some("google") });
        assert_eq!(p(&["--quiet", "--engine=google"]), google);
        assert_eq!(p(&["--engine=google", "--quiet"]), google);
        assert_eq!(p(&["--uninstall"]), Some(Mode::Uninstall { quiet: false, delete_data: false }));
        assert_eq!(
            p(&["--uninstall", "--quiet", "--delete-data"]),
            Some(Mode::Uninstall { quiet: true, delete_data: true })
        );
    }

    #[test]
    fn the_uninstaller_never_installs() {
        let u = |args: &[&str]| parse(args.iter().copied(), true);
        assert_eq!(u(&["--quiet"]), Some(Mode::Uninstall { quiet: true, delete_data: false }));
        assert_eq!(u(&["--quiet", "--delete-data"]), Some(Mode::Uninstall { quiet: true, delete_data: true }));
        assert_eq!(u(&["--uninstall", "--quiet"]), Some(Mode::Uninstall { quiet: true, delete_data: false }));
        assert_eq!(u(&["--quiet", "--engine=google"]), None);
    }

    #[test]
    fn anything_else_is_refused() {
        for args in [
            &["--engine=google"][..], // an answer without --quiet: the wizard asks instead
            &["--engine=yahoo", "--quiet"],
            &["--engine=", "--quiet"],
            &["--quiet", "--engine=google", "--engine=bing"],
            &["--quiet", "--quiet"],
            &["--delete-data"],
            &["--quiet", "--delete-data"],
            &["--uninstall", "--engine=google"],
            &["/S"],
            &["-quiet"],
            &["--QUIET"],
            &["C:\\path"],
            &["--uninstall", "--quiet", "--delete-data", "--quiet", "--x"],
        ] {
            assert_eq!(p(args), None, "{args:?}");
        }
    }
}
