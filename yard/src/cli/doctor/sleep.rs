//! `yard doctor`'s notes on a Mac's sleep and restart settings (t-2025,
//! t-1936; identities.md section 3, "Sleep and restarts"; D-2025-1).
//!
//! Holds: The notes on the Mac where `yardd` runs: sleep on power, a laptop,
//! the FileVault lock, automatic macOS updates and no start after a power
//! cut. Each is a `note` line, never a `Check`, so none of them can fail
//! doctor or change its exit code. Yard runs none of the commands they name:
//! the only commands run here read a setting.
//!
//! Edit it for: What doctor says of a Mac's sleep and restart settings.

use std::collections::BTreeMap;
use std::process::{Command, Stdio};

/// Answers one command: its standard output, or why it could not be read.
type Run<'a> = dyn Fn(&str, &[&str]) -> Result<String, String> + 'a;

/// Runs `program` with `args` and gives its standard output, or why it
/// could not be read.
pub(super) fn run_command(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{program} did not run: {error}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(match stderr.is_empty() {
            true => format!("{program} failed: {}", output.status),
            false => stderr,
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The notes, in the order the document lists them. They are shown only on
/// a macOS host where `yardd` runs (`database` exists there); on any other
/// host there are none and no command runs. `run` answers the commands
/// `pmset`, `fdesetup` and `defaults`.
pub(super) fn lines(mac: bool, yardd_here: bool, run: &Run<'_>) -> Vec<String> {
    if !mac || !yardd_here {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let pmset = run("pmset", &["-g", "custom"]).map(|out| parse_pmset(&out));
    lines.extend(sleep_on_power(&pmset));
    lines.extend(laptop(&pmset));
    lines.extend(filevault(run));
    lines.extend(macos_updates(run));
    lines.extend(power_cut(&pmset));
    lines
}

fn note(name: &str, text: &str) -> String {
    format!("note {name}: {text}")
}

fn unreadable(name: &str, why: &str) -> String {
    format!("note {name}: can't read this setting: {why}")
}

/// What `pmset -g custom` says: the settings under its `AC Power:` section,
/// if there is one, and whether it has a `Battery Power:` section.
struct Pmset {
    ac: Option<BTreeMap<String, String>>,
    battery: bool,
}

fn parse_pmset(out: &str) -> Pmset {
    let mut section: Option<&str> = None;
    let mut ac: Option<BTreeMap<String, String>> = None;
    let mut battery = false;
    for line in out.lines() {
        let is_header = !line.starts_with(char::is_whitespace) && line.trim_end().ends_with(':');
        if is_header {
            let name = line.trim_end().trim_end_matches(':');
            match name {
                "AC Power" => {
                    ac.get_or_insert_with(BTreeMap::new);
                }
                "Battery Power" => battery = true,
                _ => {}
            }
            section = Some(name);
            continue;
        }
        if section == Some("AC Power") {
            let mut words = line.split_whitespace();
            if let (Some(key), Some(value)) = (words.next(), words.next()) {
                ac.get_or_insert_with(BTreeMap::new)
                    .insert(key.to_string(), value.to_string());
            }
        }
    }
    Pmset { ac, battery }
}

/// The AC `sleep` value, or why it cannot be read.
fn ac_value<'a>(pmset: &'a Result<Pmset, String>, key: &str) -> Result<&'a str, String> {
    let pmset = pmset.as_ref().map_err(Clone::clone)?;
    let ac = pmset
        .ac
        .as_ref()
        .ok_or_else(|| "pmset says nothing of AC Power".to_string())?;
    ac.get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("pmset gives no {key} for AC Power"))
}

fn sleep_on_power(pmset: &Result<Pmset, String>) -> Option<String> {
    const NAME: &str = "sleep on power";
    let text = "Work stops when this Mac sleeps. To keep it awake while plugged in: `sudo pmset -c sleep 0`";
    match ac_value(pmset, "sleep").and_then(|value| {
        value
            .parse::<u32>()
            .map_err(|_| format!("pmset says {value:?}"))
    }) {
        Ok(0) => None,
        Ok(_) => Some(note(NAME, text)),
        Err(why) => Some(unreadable(NAME, &why)),
    }
}

fn laptop(pmset: &Result<Pmset, String>) -> Option<String> {
    const NAME: &str = "laptop";
    match pmset {
        Ok(pmset) if pmset.battery => Some(note(
            NAME,
            "On battery, or with the lid closed, it sleeps and yard waits. To see its sleep settings: `pmset -g custom`",
        )),
        Ok(_) => None,
        Err(why) => Some(unreadable(NAME, why)),
    }
}

fn filevault(run: &Run<'_>) -> Option<String> {
    const NAME: &str = "FileVault";
    let text = "After a restart yard starts only once someone has unlocked the disk. For a planned restart, `sudo fdesetup authrestart` unlocks it once";
    match run("fdesetup", &["status"]) {
        Ok(out) if out.contains("FileVault is On") => Some(note(NAME, text)),
        Ok(out) if out.contains("FileVault is Off") => None,
        Ok(out) => Some(unreadable(NAME, &format!("fdesetup says {:?}", out.trim()))),
        Err(why) => Some(unreadable(NAME, &why)),
    }
}

fn macos_updates(run: &Run<'_>) -> Option<String> {
    const NAME: &str = "macOS updates";
    let text = "It may restart in the night, and yard then waits for the unlock. To see the setting: `defaults read /Library/Preferences/com.apple.SoftwareUpdate AutomaticallyInstallMacOSUpdates`. To change it: System Settings, General, Software Update";
    let key = [
        "read",
        "/Library/Preferences/com.apple.SoftwareUpdate",
        "AutomaticallyInstallMacOSUpdates",
    ];
    match run("defaults", &key) {
        Ok(out) => match out.trim() {
            "1" => Some(note(NAME, text)),
            "0" => None,
            other => Some(unreadable(NAME, &format!("defaults says {other:?}"))),
        },
        Err(why) => Some(unreadable(NAME, &why)),
    }
}

fn power_cut(pmset: &Result<Pmset, String>) -> Option<String> {
    const NAME: &str = "power cut";
    let text =
        "It does not start after a power cut. To start it by itself: `sudo pmset -a autorestart 1`";
    match ac_value(pmset, "autorestart") {
        Ok("0") => Some(note(NAME, text)),
        Ok("1") => None,
        Ok(other) => Some(unreadable(NAME, &format!("pmset says {other:?}"))),
        // A laptop with no autorestart value: its battery carries a power cut.
        Err(_) if matches!(pmset, Ok(pmset) if pmset.battery) => None,
        Err(why) => Some(unreadable(NAME, &why)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP: &str =
        "AC Power:\n displaysleep         10\n sleep                10\n autorestart          0\n";
    const LAPTOP: &str = "Battery Power:\n displaysleep         2\n sleep                1\n\nAC Power:\n displaysleep         10\n sleep                0\n autorestart          1\n";
    /// Every setting off, so a test's only notes are the ones it means.
    const DESKTOP_OFF: &str = "AC Power:\n sleep 0\n autorestart 1\n";

    /// Stand-ins for the three commands: each answer is `Ok` stdout or an
    /// `Err` reason. Any other program is a test failure.
    struct Host<'a> {
        pmset: Result<&'a str, &'a str>,
        fdesetup: Result<&'a str, &'a str>,
        defaults: Result<&'a str, &'a str>,
    }

    impl Host<'_> {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
            let answer = match program {
                "pmset" => {
                    assert_eq!(args, ["-g", "custom"]);
                    self.pmset
                }
                "fdesetup" => {
                    assert_eq!(args, ["status"]);
                    self.fdesetup
                }
                "defaults" => {
                    assert_eq!(
                        args,
                        [
                            "read",
                            "/Library/Preferences/com.apple.SoftwareUpdate",
                            "AutomaticallyInstallMacOSUpdates",
                        ]
                    );
                    self.defaults
                }
                other => panic!("doctor ran {other}, not a stand-in"),
            };
            answer.map(String::from).map_err(String::from)
        }
    }

    fn stand_ins<'a>(
        pmset: Result<&'a str, &'a str>,
        fdesetup: Result<&'a str, &'a str>,
        defaults: Result<&'a str, &'a str>,
    ) -> Host<'a> {
        Host {
            pmset,
            fdesetup,
            defaults,
        }
    }

    fn mac_with_yardd(host: &Host) -> Vec<String> {
        lines(true, true, &|program, args| host.run(program, args))
    }

    #[test]
    fn a_desktop_with_each_setting_on_shows_its_note_in_order() {
        let host = stand_ins(Ok(DESKTOP), Ok("FileVault is On."), Ok("1\n"));
        let notes = mac_with_yardd(&host);
        let names: Vec<&str> = notes
            .iter()
            .map(|line| line.split(':').next().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "note sleep on power",
                "note FileVault",
                "note macOS updates",
                "note power cut"
            ],
            "{notes:?}"
        );
        assert!(notes[0].ends_with("`sudo pmset -c sleep 0`"), "{notes:?}");
        assert!(
            notes[3].ends_with("`sudo pmset -a autorestart 1`"),
            "{notes:?}"
        );
        assert!(
            notes.iter().all(|line| !line.contains("laptop")),
            "{notes:?}"
        );
    }

    #[test]
    fn each_note_is_absent_when_its_setting_is_off() {
        let host = stand_ins(Ok(DESKTOP_OFF), Ok("FileVault is Off."), Ok("0\n"));
        assert_eq!(mac_with_yardd(&host), Vec::<String>::new());
    }

    #[test]
    fn a_laptop_gets_its_note_and_its_battery_carries_a_missing_power_cut_value() {
        let laptop_no_autorestart = "Battery Power:\n sleep 1\n\nAC Power:\n sleep 0\n";
        let host = stand_ins(Ok(laptop_no_autorestart), Ok("FileVault is Off."), Ok("0"));
        assert_eq!(
            mac_with_yardd(&host),
            [
                "note laptop: On battery, or with the lid closed, it sleeps and yard waits. To see its sleep settings: `pmset -g custom`"
            ]
        );

        let host = stand_ins(Ok(LAPTOP), Ok("FileVault is Off."), Ok("0"));
        assert_eq!(
            mac_with_yardd(&host),
            [
                "note laptop: On battery, or with the lid closed, it sleeps and yard waits. To see its sleep settings: `pmset -g custom`"
            ]
        );
    }

    #[test]
    fn an_unreadable_setting_says_why_and_never_guesses() {
        let host = stand_ins(Err("pmset failed"), Ok("FileVault is Off."), Ok("0"));
        assert_eq!(
            mac_with_yardd(&host),
            [
                "note sleep on power: can't read this setting: pmset failed",
                "note laptop: can't read this setting: pmset failed",
                "note power cut: can't read this setting: pmset failed",
            ]
        );

        let host = stand_ins(
            Ok(DESKTOP_OFF),
            Ok("fdesetup: weird output"),
            Err("defaults does not exist"),
        );
        let notes = mac_with_yardd(&host);
        assert_eq!(
            notes,
            [
                "note FileVault: can't read this setting: fdesetup says \"fdesetup: weird output\"",
                "note macOS updates: can't read this setting: defaults does not exist",
            ],
            "{notes:?}"
        );

        let host = stand_ins(Ok(DESKTOP_OFF), Ok("FileVault is Off."), Ok(""));
        assert_eq!(
            mac_with_yardd(&host),
            ["note macOS updates: can't read this setting: defaults says \"\""]
        );
    }

    #[test]
    fn a_desktop_with_no_autorestart_or_sleep_value_cannot_read_those_notes() {
        let host = stand_ins(
            Ok("AC Power:\n displaysleep 10\n"),
            Ok("FileVault is Off."),
            Ok("0"),
        );
        assert_eq!(
            mac_with_yardd(&host),
            [
                "note sleep on power: can't read this setting: pmset gives no sleep for AC Power",
                "note power cut: can't read this setting: pmset gives no autorestart for AC Power",
            ]
        );
    }

    #[test]
    fn the_notes_never_fail_doctor() {
        let host = stand_ins(Ok(DESKTOP), Err("fdesetup missing"), Err("no key"));
        assert!(mac_with_yardd(&host).len() > 3);
        for line in mac_with_yardd(&host) {
            assert!(line.starts_with("note "), "{line}");
        }
    }

    #[test]
    fn no_notes_and_no_command_on_linux_or_on_a_mac_without_yardd() {
        let never = |program: &str, _: &[&str]| -> Result<String, String> {
            panic!("doctor ran {program} where it should not")
        };
        assert_eq!(lines(false, true, &never), Vec::<String>::new());
        assert_eq!(lines(true, false, &never), Vec::<String>::new());
    }
}
