//! `yard report write` (console-api.md, Standing reports): who may write,
//! and what a file must hold.

use super::*;

const SETTING: &str = r#"
[repos."example/widgets".report]
owner = "flywheel"
title = "Widgets"
"#;

fn world(name: &str) -> World {
    World::on(name, &(testing::full("yard.db") + SETTING))
}

fn write(world: &World, from: &str, file: &str) -> Result<Output, CliError> {
    let args = [
        "report",
        "write",
        "--repo",
        "example/widgets",
        "--file",
        "-",
        "--from",
        from,
    ];
    world.yard_with_stdin(&args, file)
}

fn kept(world: &World) -> Option<String> {
    world
        .store
        .latest_report("example/widgets")
        .unwrap()
        .map(|report| report.by)
}

const LEAST: &str = r#"{"verdict":{"state":"good","line":"On track."},"findings":[]}"#;

#[test]
fn the_report_owner_and_admin_write_and_another_role_is_refused() {
    let world = world("report-who");
    let refused = write(&world, "surveyor", LEAST).unwrap_err();
    assert_eq!(refused.to_string(), "only flywheel writes Widgets's report");
    assert_eq!(kept(&world), None);
    for from in ["flywheel", "admin"] {
        write(&world, from, LEAST).unwrap();
        assert_eq!(kept(&world).as_deref(), Some(from));
    }
    let other = ["report", "write", "--repo", "example/none", "--file", "-"];
    let refused = world.yard_with_stdin(&[&other[..], &["--from", "admin"]].concat(), LEAST);
    assert!(refused.unwrap_err().to_string().contains("example/none"));
    let bare = World::new("report-unset");
    let refused = write(&bare, "flywheel", LEAST).unwrap_err();
    assert!(
        refused.to_string().contains("names no report owner"),
        "{refused}"
    );
}

#[test]
fn a_broken_file_is_refused_naming_the_field_and_stores_nothing() {
    let world = world("report-shape");
    let verdict = r#""verdict":{"state":"good","line":"x"}"#;
    let finding = |finding: &str| format!(r#"{{{verdict},"findings":[{finding}]}}"#);
    let claim = r#""state":"good","claim":"c""#;
    for (file, named) in [
        ("[]".to_string(), "not a JSON object"),
        ("{".to_string(), "not JSON"),
        (r#"{"findings":[]}"#.to_string(), "`verdict` is required"),
        (format!("{{{verdict}}}"), "`findings` is required"),
        (
            format!(r#"{{{verdict},"findings":null}}"#),
            "`findings` is required",
        ),
        (
            r#"{"verdict":{"state":"fine","line":"x"},"findings":[]}"#.to_string(),
            "`verdict.state`",
        ),
        (
            r#"{"verdict":{"state":"good","line":" "},"findings":[]}"#.to_string(),
            "`verdict.line` is blank",
        ),
        (
            finding(&format!(r#"{{{claim}}},{{{claim},"dong":"x"}}"#)),
            "unknown field `findings[1].dong`",
        ),
        (
            finding(r#"{"state":"good"}"#),
            "`findings[0].claim` is required",
        ),
        (
            finding(&format!(r#"{{{claim},"doing":"  "}}"#)),
            "`findings[0].doing` is blank",
        ),
        (
            finding(&format!(r#"{{{claim},"figure":{{"unit":"%"}}}}"#)),
            "`findings[0].figure.value` is required",
        ),
        (
            finding(&format!(
                r#"{{{claim},"figure":{{"value":1,"series":["2"]}}}}"#
            )),
            "`findings[0].figure.series[0]`",
        ),
        (
            format!(r#"{{{verdict},"findings":[],"path":[{{"here":true}}]}}"#),
            "`path[0].name` is required",
        ),
        (
            format!(r#"{{{verdict},"findings":[],"detail":[{{"name":"n","summary":"s"}}]}}"#),
            "`detail[0].body` is required",
        ),
    ] {
        let refused = write(&world, "flywheel", &file).unwrap_err().to_string();
        assert!(refused.contains(named), "{file}: {refused}");
    }
    assert_eq!(kept(&world), None);
}

/// yardd opens no path a caller names: the client sends the file's text.
#[test]
fn the_client_sends_the_file_as_text() {
    let world = World::new("report-request");
    let path = world.dir.join("report.json");
    std::fs::write(&path, LEAST).unwrap();
    let args = ["yard", "--config", "c", "report", "write", "--repo", "a/b"];
    let file = ["--file", path.to_str().unwrap(), "--from", "flywheel"];
    let cli = Cli::try_parse_from(args.iter().chain(&file)).unwrap();
    let sent = request(&cli.command).unwrap();
    assert_eq!(sent.stdin, LEAST);
    let Command::Report {
        command: ReportCommand::Write { file, .. },
    } = sent.command
    else {
        panic!("not a report write");
    };
    assert_eq!(file.as_deref(), Some(Path::new("-")));
}
