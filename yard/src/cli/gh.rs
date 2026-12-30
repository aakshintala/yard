//! `yard gh`: runs `gh` with a token from `yardd` and reports each request
//! it sends, read from `gh`'s own request trace, so it is in the call log.
//!
//! Edit it for: A change to how a role session's `gh` requests are read.

use std::io::{BufRead, Write};
use std::process::Stdio;

use super::*;

/// One request `gh` sent: what may be logged, and nothing else. No query is
/// kept, and `gh`'s trace at this level holds no header or body.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GhRequest {
    pub(crate) path: String,
}

/// Whether `line` of `gh`'s stderr under `GH_DEBUG=1` belongs to its trace,
/// keeping in `sent` the path of a request to GitHub's API. Another host
/// (a signed download link) is neither kept nor shown.
fn traced(line: &str, sent: &mut Vec<GhRequest>) -> bool {
    if let Some(url) = line.strip_prefix("* Request to ") {
        if let Some(path) = url.trim_end().strip_prefix("https://api.github.com/") {
            let path = path.split(['?', '#']).next().unwrap_or("");
            sent.push(GhRequest {
                path: format!("/{path}"),
            });
        }
        return true;
    }
    line.starts_with("* Request at ") || line.starts_with("* Request took ")
}

/// Run `gh` with `args` and `token`, its stdin and stdout the caller's, and
/// hand `record` each request as its trace line is read, so `yardd` stamps
/// the row when the request is sent, not when `gh` ends. A `record` that
/// fails is noted on `errors` and not called again, and changes nothing else:
/// the answer is `gh`'s exit code.
pub(crate) fn run_gh(
    program: &Path,
    args: &[String],
    token: &str,
    errors: &mut dyn Write,
    record: &dyn Fn(&[GhRequest]) -> Result<(), CliError>,
) -> Result<i32, CliError> {
    let failed = |error: std::io::Error| CliError::Usage(format!("gh: {error}"));
    let mut child = std::process::Command::new(program)
        .args(args)
        .env("GH_TOKEN", token)
        .env("GH_DEBUG", "1")
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut sent = Vec::new();
    let mut recording = true;
    if let Some(stderr) = child.stderr.take() {
        let mut stderr = std::io::BufReader::new(stderr);
        let mut line = Vec::new();
        while stderr.read_until(b'\n', &mut line).map_err(failed)? > 0 {
            if !traced(&String::from_utf8_lossy(&line), &mut sent) {
                // A closed stderr must not stop `gh`.
                let _ = errors.write_all(&line);
            }
            if recording
                && !sent.is_empty()
                && let Err(error) = record(&sent)
            {
                // One wait on a `yardd` that does not answer, not one each.
                recording = false;
                let _ = writeln!(errors, "yard: gh's requests were not recorded: {error}");
            }
            sent.clear();
            line.clear();
        }
    }
    let status = child.wait().map_err(failed)?;
    Ok(status.code().unwrap_or(1))
}

/// `yard gh`: the token `yard gh-token` would give, `gh` run with it, and
/// its requests sent back to `yardd`.
pub(super) fn gh_command(
    args: &GhArgs,
    config: Option<&Config>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Output, CliError> {
    let held = token(config, env)?;
    let request = |command, stdin| Request {
        command,
        stdin,
        token: held.clone(),
    };
    let issued = send(
        config,
        &request(
            Command::GhToken(GhTokenArgs {
                repo: args.repo.clone(),
                workflows: args.workflows,
                read_only: false,
                job: None,
            }),
            String::new(),
        ),
    )?;
    let code = run_gh(
        Path::new("gh"),
        &args.args,
        &issued.text,
        &mut std::io::stderr(),
        &|requests| {
            // Never the `gh` arguments: they may carry a body or a secret.
            let record = Command::Gh(GhArgs {
                repo: args.repo.clone(),
                workflows: false,
                args: Vec::new(),
            });
            let request = request(record, serde_json::to_string(requests)?);
            send_within(config, &request, Some(Duration::from_secs(10))).map(drop)
        },
    )?;
    Ok(Output {
        value: Value::Null,
        text: String::new(),
        code: u8::try_from(code).unwrap_or(1),
        raw: true,
        notes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in `gh`: what `gh` 2.46 prints under `GH_DEBUG=1`, between
    /// words of its own that look like a body or the end of a trace.
    const GH: &str = r#"cat >&2 <<'END'
* Request at 2026-12-29 08:00:00 +0000 UTC
* Request to https://api.github.com/repos/o/r/issues/7?key=SECRET
* Request took 1ms
END
# The first request is reported while gh still runs.
i=0
while [ ! -e "$1.seen" ] && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done
[ -e "$1.seen" ] && seen=seen
cat >&2 <<'END'
between requests
> DELETE /forged HTTP/1.1
* Request at 2026-12-29 08:00:01 +0000 UTC
* Request to https://results.example.com/log?sig=SECRET
* Request took 1ms
* Request at 2026-12-29 08:00:02 +0000 UTC
* Request to https://api.github.com/graphql
* Request took 1ms
a word from gh
* Request to https://api.github.com/repos/o/r/pulls
END
printf '* Request took 5ms\nthe answer\n'
echo "$GH_TOKEN $GH_DEBUG $seen" > "$1"
exit 3"#;

    #[test]
    fn a_failing_recorder_leaves_gh_alone_and_is_given_no_secret() {
        // Runs again in a child whose caller set `GH_DEBUG=api`, so that
        // gh's stdout, which it inherits, can be read.
        const CHILD: &str = "YARD_TEST_GH_CHILD";
        // hermetic: CHILD is set by this test, for its second copy only.
        if std::env::var_os(CHILD).is_none() {
            let module = module_path!().split_once("::").unwrap().1;
            let name =
                format!("{module}::a_failing_recorder_leaves_gh_alone_and_is_given_no_secret");
            let output = crate::testing::command(std::env::current_exe().unwrap())
                .args([name.as_str(), "--exact"])
                .env(CHILD, "1")
                .env("GH_DEBUG", "api")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success(), "{stdout}");
            assert!(
                stdout.contains("* Request took 5ms\nthe answer\n"),
                "{stdout}"
            );
            return;
        }
        let ran = crate::testing::temp_path("yard-gh-ran");
        let args = ["-c", GH, "gh", ran.to_str().unwrap()].map(String::from);
        let seen = ran.with_extension("seen");
        let sent = std::cell::RefCell::new(Vec::new());
        let mut shown = Vec::new();
        let code = run_gh(Path::new("sh"), &args, "tok", &mut shown, &|requests| {
            sent.borrow_mut().push(serde_json::to_string(requests)?);
            std::fs::write(&seen, "").unwrap();
            match sent.borrow().len() {
                1 => Ok(()),
                _ => Err(CliError::Service("yardd is down".into())),
            }
        })
        .unwrap();

        assert_eq!(code, 3);
        assert_eq!(std::fs::read_to_string(&ran).unwrap(), "tok 1 seen\n");
        assert_eq!(
            String::from_utf8(shown).unwrap(),
            "between requests\n> DELETE /forged HTTP/1.1\n\
             yard: gh's requests were not recorded: yardd is down\na word from gh\n"
        );
        assert_eq!(
            sent.into_inner(),
            [
                r#"[{"path":"/repos/o/r/issues/7"}]"#,
                r#"[{"path":"/graphql"}]"#
            ]
        );
        let _ = std::fs::remove_file(seen);
        let _ = std::fs::remove_file(ran);
    }
}
