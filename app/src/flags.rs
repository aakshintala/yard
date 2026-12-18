//! The app's own command-line flags (`app.md`, The toolkit): `--data-dir <dir>` keeps every file
//! the app writes under `<dir>`, and `--measure-state <state>` puts the app's own window in a
//! state to measure (`app-footprint.md`, How to measure), and `--start-check` starts the app only
//! to check that Rune's delegate on the Mac can still take the push address's two methods (`app.md`,
//! The toolkit), exiting 0 when it can and 1 when it cannot. Every other argument is Rune's.
//!
//! They are read as OS strings; an empty `--data-dir` is an error.

use std::ffi::OsString;
use std::path::PathBuf;

use rune::prefs::Prefs;

/// A state `--measure-state` puts the window in, once the first reads land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    /// The window is hidden.
    Hidden,
    /// The window is minimised.
    Minimised,
    /// The longest open channel scrolls from its foot to its top and back, over and over.
    Scrolling,
}

impl Measure {
    pub fn name(self) -> &'static str {
        match self {
            Measure::Hidden => "hidden",
            Measure::Minimised => "minimised",
            Measure::Scrolling => "scrolling",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    /// Where prefs, pictures and attached files go in place of the default directory. With it
    /// the app writes no credential: a copy run this way leaves the owner's copy alone.
    pub data_dir: Option<PathBuf>,
    pub measure: Option<Measure>,
    /// Start, check Rune's delegate on the Mac, say what was found and exit.
    pub start_check: bool,
}

/// A flag's value: the next argument, unless that is another flag. `--data-dir --measure-state
/// scrolling` is a missing directory, not a directory called `--measure-state`.
fn value<I: Iterator<Item = OsString>>(
    args: &mut std::iter::Peekable<I>,
    need: &str,
) -> Result<OsString, String> {
    args.next_if(|a| !a.as_encoded_bytes().starts_with(b"--"))
        .ok_or_else(|| need.to_string())
}

impl Flags {
    /// Reads the app's flags out of `args` (without the program name), leaving the rest to Rune.
    /// A flag with no value, an empty directory, or a state that is not one of the three, is an
    /// error. A directory is taken as given, in any bytes the machine's paths hold; a relative
    /// one is made absolute against the current directory here, once.
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Flags, String> {
        let mut flags = Flags::default();
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--data-dir") => {
                    let need = "--data-dir needs a directory";
                    let dir = value(&mut args, need)?;
                    if dir.is_empty() {
                        return Err(need.to_string());
                    }
                    let dir = std::path::absolute(&dir).map_err(|e| format!("--data-dir: {e}"))?;
                    flags.data_dir = Some(dir);
                }
                Some("--measure-state") => {
                    let state = value(
                        &mut args,
                        "--measure-state needs hidden, minimised or scrolling",
                    )?;
                    flags.measure = Some(match state.to_str() {
                        Some("hidden") => Measure::Hidden,
                        Some("minimised") => Measure::Minimised,
                        Some("scrolling") => Measure::Scrolling,
                        _ => {
                            return Err(format!(
                                "--measure-state {}: not hidden, minimised or scrolling",
                                state.to_string_lossy()
                            ));
                        }
                    });
                }
                Some("--start-check") => flags.start_check = true,
                _ => {}
            }
        }
        Ok(flags)
    }

    /// The prefs to open: `<dir>/prefs.json` with `--data-dir`, the default ones without. The
    /// app's pictures and attached files sit beside the prefs file.
    pub fn prefs(&self, app_id: &str) -> Prefs {
        match &self.data_dir {
            Some(dir) => Prefs::at(dir.join("prefs.json")),
            None => Prefs::open(app_id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Flags, String> {
        Flags::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn no_flags_is_the_default() {
        assert_eq!(parse(&[]), Ok(Flags::default()));
    }

    #[test]
    fn both_flags_parse_and_rune_s_are_left_alone() {
        let flags = parse(&[
            "--text-scale",
            "1.5",
            "--data-dir",
            "/tmp/yard-measure",
            "--measure-state",
            "scrolling",
        ])
        .unwrap();
        assert_eq!(flags.data_dir, Some(PathBuf::from("/tmp/yard-measure")));
        assert_eq!(flags.measure, Some(Measure::Scrolling));
    }

    #[test]
    fn start_check_parses_alone_or_with_the_others() {
        assert!(parse(&["--start-check"]).unwrap().start_check);
        let flags = parse(&["--data-dir", "/tmp/x", "--start-check"]).unwrap();
        assert!(flags.start_check);
        assert_eq!(flags.data_dir, Some(PathBuf::from("/tmp/x")));
        assert!(!parse(&["--data-dir", "/tmp/x"]).unwrap().start_check);
    }

    #[test]
    fn each_state_parses() {
        for (name, state) in [
            ("hidden", Measure::Hidden),
            ("minimised", Measure::Minimised),
            ("scrolling", Measure::Scrolling),
        ] {
            let flags = parse(&["--measure-state", name]).unwrap();
            assert_eq!(flags.measure, Some(state));
            assert_eq!(state.name(), name);
        }
    }

    #[test]
    fn an_unknown_state_or_a_missing_value_is_an_error() {
        assert!(parse(&["--measure-state", "minimized"]).is_err());
        assert!(parse(&["--measure-state"]).is_err());
        assert!(parse(&["--data-dir"]).is_err());
    }

    /// A flag's value is never the next flag: it would be taken as the directory or the state and
    /// the other flag lost.
    #[test]
    fn a_flag_followed_by_a_flag_has_no_value() {
        let err = parse(&["--data-dir", "--measure-state", "scrolling"]).unwrap_err();
        assert_eq!(err, "--data-dir needs a directory");
        let err = parse(&["--measure-state", "--data-dir", "/tmp/x"]).unwrap_err();
        assert!(err.starts_with("--measure-state needs"), "{err}");
    }

    /// An empty directory (an unset shell variable) is not the current directory: it is refused
    /// before the app reads or writes anything.
    #[test]
    fn an_empty_data_dir_is_an_error() {
        assert_eq!(
            parse(&["--data-dir", ""]),
            Err("--data-dir needs a directory".to_string())
        );
        assert!(parse(&["--measure-state", "hidden", "--data-dir", ""]).is_err());
    }

    /// A relative directory is read against the current directory when the app starts, so a later
    /// change of directory does not move it.
    #[test]
    fn a_relative_data_dir_is_made_absolute_once() {
        let flags = parse(&["--data-dir", "measure/copy"]).unwrap();
        let dir = flags.data_dir.unwrap();
        assert!(dir.is_absolute(), "{dir:?}");
        assert!(dir.ends_with("measure/copy"), "{dir:?}");
        assert_eq!(dir, std::env::current_dir().unwrap().join("measure/copy"));
    }

    /// A macOS path need not be UTF-8: the directory is kept byte for byte.
    #[cfg(unix)]
    #[test]
    fn a_data_dir_that_is_not_utf8_is_kept() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};

        let bytes = b"/tmp/yard-\xff-copy".to_vec();
        let args = [
            OsString::from("--data-dir"),
            OsString::from_vec(bytes.clone()),
        ];
        let flags = Flags::parse(args).unwrap();
        assert_eq!(flags.data_dir.unwrap().as_os_str().as_bytes(), &bytes[..]);
    }

    #[test]
    fn a_data_dir_keeps_the_prefs_under_it() {
        let dir = std::env::temp_dir().join("yard-app-flags-test");
        let flags = Flags {
            data_dir: Some(dir.clone()),
            ..Flags::default()
        };
        let prefs = flags.prefs("dev.yard.app");
        assert_eq!(prefs.path(), Some(dir.join("prefs.json").as_path()));
        assert_eq!(
            crate::pictures::dir(prefs.path()),
            Some(dir.join("pictures"))
        );
    }
}
