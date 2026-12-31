//! `scripts/slow-job-warning.py` (t-1530): past 80% of its time limit a CI
//! job warns with its time and ten slowest tests, in the step then running and
//! again at its end, and never fails for it.

use crate::hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

/// When every job here started, on the test's own clock, in epoch seconds.
const STARTED: u64 = 1_000_000;

/// A new scratch dir for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The script, for a job with a 10-minute limit whose steps share `dir`.
fn script(dir: &Path) -> std::process::Command {
    let mut command = hermetic::command("python3");
    command
        .arg(Path::new(CRATE).join("scripts/slow-job-warning.py"))
        .env("JOB_STARTED", STARTED.to_string())
        .env("JOB_LIMIT_MINUTES", "10")
        .env("RUNNER_TEMP", dir);
    command
}

/// What the script prints as the last step of a job that has run `took`
/// seconds by the test's clock; it must succeed.
fn last_step(dir: &Path, took: u64, junit: &Path) -> String {
    let clock = dir.join("clock");
    std::fs::write(&clock, (STARTED + took).to_string()).unwrap();
    let output = script(dir)
        .arg("--clock")
        .arg(&clock)
        .arg("--junit")
        .arg(junit)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// Runs `step` as a step of a job that has run `took` seconds, by a clock the
/// step can move: the file `$CLOCK`. Its exit status and output.
fn step(dir: &Path, took: u64, step: &str) -> (Option<i32>, String) {
    let clock = dir.join("clock");
    std::fs::write(&clock, (STARTED + took).to_string()).unwrap();
    let file = dir.join("step");
    std::fs::write(&file, step).unwrap();
    let output = script(dir)
        .arg("--clock")
        .arg(&clock)
        .args(["--junit", "no-such-report.xml", "--run"])
        .arg(&file)
        .env("CLOCK", &clock)
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout).unwrap();
    (output.status.code(), said)
}

/// A report in `dir` of twelve tests, `test_n` taking `n` seconds.
fn report(dir: &Path) -> PathBuf {
    let cases: String = (1..=12)
        .map(|n| format!("<testcase name=\"test_{n}\" time=\"{n}.0\"/>"))
        .collect();
    let path = dir.join("junit.xml");
    let text = format!("<testsuites><testsuite name=\"yard\">{cases}</testsuite></testsuites>");
    std::fs::write(&path, text).unwrap();
    path
}

#[test]
fn a_job_past_80_percent_warns_with_its_ten_slowest_tests() {
    let dir = scratch("slow-job-past");
    let said = last_step(&dir, 481, &report(&dir));
    let start = "::warning title=Slow job::the job took 8m01s, over 80%25 of its 10-minute limit.";
    assert!(said.starts_with(start), "{said}");
    assert_eq!(said.lines().count(), 1, "one workflow command: {said}");
    let tests: Vec<&str> = said.trim().split("%0A").skip(2).collect();
    let expected: Vec<String> = (3..=12)
        .rev()
        .map(|n| format!("{n}s yard test_{n}"))
        .collect();
    assert_eq!(tests, expected);
}

#[test]
fn a_job_at_80_percent_does_not_warn() {
    let dir = scratch("slow-job-at");
    let said = last_step(&dir, 480, &report(&dir));
    assert_eq!(said, "the job took 8m00s of its 10 minutes\n");
}

/// A job cancelled during its tests has no report, and still warns.
#[test]
fn a_slow_job_with_no_report_still_warns() {
    let dir = scratch("slow-job-no-report");
    let said = last_step(&dir, 600, Path::new("no-such-report.xml"));
    assert!(said.starts_with("::warning"), "{said}");
    assert!(said.contains("no test report"), "{said}");
}

/// As CI runs it, on the host's clock: the job started long ago.
#[test]
fn the_hosts_clock_is_read_when_no_other_is_given() {
    let dir = scratch("slow-job-host-clock");
    let output = script(&dir).output().unwrap();
    assert!(output.status.success());
    assert!(output.stdout.starts_with(b"::warning"));
}

/// The limit cancels a job in the middle of a step, so the warning is printed
/// while the step still runs: this one ends only once it has been, and it
/// moves the clock past the mark itself. The next step does not repeat it.
#[test]
fn a_step_still_running_at_the_mark_warns_then_and_once() {
    let dir = scratch("slow-job-running");
    let (status, said) = step(
        &dir,
        100,
        &format!(
            r#"echo "        PASS [   7.012s] (  1/120) yard::suite restarts::quick"
echo "        SLOW [> 60.000s] (───────) yard::suite restarts::stuck" >&2
echo {} > "$CLOCK.new"
mv "$CLOCK.new" "$CLOCK"
until [ -e "$RUNNER_TEMP/slow-job-warned" ]; do sleep 0.1; done
echo ended
"#,
            STARTED + 481
        ),
    );
    assert_eq!(status, Some(0));
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 4, "{said}");
    assert_eq!(
        lines[2],
        "::warning title=Slow job::the job took 8m01s, over 80%25 of its 10-minute limit.\
         %0ASlowest tests:%0A>60s yard::suite restarts::stuck%0A7s yard::suite restarts::quick"
    );
    assert_eq!(lines[3], "ended");

    let (_, said) = step(&dir, 500, "echo next");
    assert_eq!(said, "next\n");
}

/// The mark can fall in an action, which has no shell to warn from: the step
/// after it warns, though it prints nothing of its own.
#[test]
fn a_step_that_starts_past_the_mark_warns() {
    let dir = scratch("slow-job-after-action");
    let (status, said) = step(&dir, 481, "true");
    assert_eq!(status, Some(0));
    assert!(said.starts_with("::warning"), "{said}");
}

/// An action that hangs across the mark must end before the job's limit, with
/// a step that warns right after it: so each has a limit of its own, shorter
/// than the 20% of the job's time that is left at the mark.
#[test]
fn an_action_cannot_run_from_the_mark_to_the_jobs_limit() {
    let path = Path::new(CRATE).join("../.github/workflows/yard.yml");
    let workflow = std::fs::read_to_string(path).unwrap();
    let path = Path::new(CRATE).join("../.github/workflows/yard-macos.yml");
    let macos = std::fs::read_to_string(path).unwrap();
    // Parsed, as a step may be an alias of another job's.
    let parse = |text: &str| {
        yaml_rust2::YamlLoader::load_from_str(text)
            .unwrap()
            .remove(0)
    };
    let (workflow, macos) = (parse(&workflow), parse(&macos));
    let is_action = |step: &yaml_rust2::Yaml| step["uses"].as_str().is_some();
    let warns = |step: &yaml_rust2::Yaml| {
        let script = "slow-job-warning.py";
        step["run"].as_str().is_some_and(|run| run.contains(script))
            || step["shell"].as_str().is_none_or(|sh| sh.contains(script))
    };
    for (name, actions) in [
        ("check", 5),
        ("check-macos", 4),
        ("build", 5),
        ("tests", 4),
        ("lint", 2),
        ("root", 4),
    ] {
        let file = if name == "check-macos" {
            &macos
        } else {
            &workflow
        };
        let job = &file["jobs"][name];
        let limit = job["timeout-minutes"].as_i64().unwrap();
        let steps = job["steps"].as_vec().unwrap();
        let mut seen = 0;
        for (at, step) in steps.iter().enumerate().filter(|(_, s)| is_action(s)) {
            let own = step["timeout-minutes"].as_i64();
            assert!(own.is_some_and(|own| own * 5 < limit), "{name}: {step:?}");
            let next = steps.get(at + 1).expect("a step after each action");
            assert!(
                !is_action(next) && warns(next),
                "{name}: {step:?}\n{next:?}"
            );
            seen += 1;
        }
        assert_eq!(seen, actions, "{name}");
    }
}

/// As the shell of every step, it changes nothing else about one: `bash -e`,
/// its output and its status.
#[test]
fn a_step_keeps_its_output_and_its_status() {
    let dir = scratch("slow-job-status");
    assert_eq!(
        step(&dir, 0, "printf 'a\\nb'; exit 7"),
        (Some(7), "a\nb".to_string())
    );
    assert_eq!(step(&dir, 0, "false\necho on"), (Some(1), String::new()));
}

/// A step cannot read its job's `timeout-minutes`, so each job that warns
/// repeats it: the two must agree. Its steps run under the script.
#[test]
fn each_job_that_warns_passes_its_own_time_limit() {
    let workflow: String = ["yard.yml", "yard-macos.yml"]
        .iter()
        .map(|file| Path::new(CRATE).join("../.github/workflows").join(file))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    let after = |text: &str, key: &str| -> Option<u64> {
        let rest = &text[text.find(key)? + key.len()..];
        rest.split_whitespace().next()?.parse().ok()
    };
    // A job's name is a line indented two spaces.
    let mut jobs: Vec<String> = Vec::new();
    for line in workflow.lines() {
        if line.starts_with("  ") && !line.starts_with("   ") && line.ends_with(':') {
            jobs.push(String::new());
        }
        if let Some(job) = jobs.last_mut() {
            job.push_str(line);
            job.push('\n');
        }
    }
    let mut warned = Vec::new();
    for job in &jobs {
        if job.contains("slow-job-warning.py") {
            assert_eq!(
                after(&job.replace('"', " "), "JOB_LIMIT_MINUTES:"),
                after(job, "timeout-minutes:"),
                "{job}"
            );
            let shell = "        shell: python3 scripts/slow-job-warning.py --run {0}\n";
            assert!(job.contains(shell), "{job}");
            warned.push(job.lines().next().unwrap().trim().to_string());
        }
    }
    assert_eq!(
        warned,
        [
            "check:",
            "build:",
            "tests:",
            "lint:",
            "root:",
            "check-macos:"
        ]
    );
}
