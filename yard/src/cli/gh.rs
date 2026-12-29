//! `yard gh`: runs `gh` with a token from `yardd` and reports each request
//! it sends, read from `gh`'s own API trace, so it is in the call log.
//!
//! Edit it for: A change to how a role session's `gh` requests are read.

use std::io::{BufRead, Write};
use std::process::Stdio;

use super::*;

/// One request `gh` sent: what may be logged, and nothing else. No query,
/// header other than the rate limit, or body is kept.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct GhRequest {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) status: Option<u16>,
    pub(crate) remaining: Option<i64>,
    pub(crate) limit: Option<i64>,
    pub(crate) reset: Option<i64>,
    pub(crate) resource: Option<String>,
}

#[derive(Default)]
enum Part {
    /// Not in the trace: `gh`'s own words.
    #[default]
    Outside,
    Request,
    Headers,
    /// Bodies and whatever else the trace holds.
    Rest,
}

/// Splits `gh`'s stderr under `GH_DEBUG=api` into the trace, which is read
/// and dropped, and the rest, which is the user's.
///
/// A body may hold lines that look like the trace's own, so nothing after
/// the first request is known to be `gh`'s until `gh` ends: it is `held`,
/// and dropped if the trace goes on.
#[derive(Default)]
struct Trace {
    part: Part,
    current: Option<GhRequest>,
    done: Vec<GhRequest>,
    /// Whether a request has begun.
    begun: bool,
    held: Vec<u8>,
}

impl Trace {
    /// Takes one line of `gh`'s stderr; whether to show it now.
    fn take(&mut self, raw: &[u8]) -> bool {
        let line = String::from_utf8_lossy(raw);
        if self.line(line.trim_end()) {
            if self.begun {
                self.held.extend_from_slice(raw);
                return false;
            }
            return true;
        }
        self.held.clear();
        false
    }

    /// Whether `line` is outside the trace.
    fn line(&mut self, line: &str) -> bool {
        // Only between requests: inside one, this is a body's line.
        if matches!(self.part, Part::Outside) && line.starts_with("* Request at ") {
            self.finish();
            self.part = Part::Request;
            self.begun = true;
            return false;
        }
        // Also when outside: an earlier such line was a body's.
        if self.begun && line.starts_with("* Request took ") {
            self.finish();
            self.part = Part::Outside;
            return false;
        }
        if matches!(self.part, Part::Outside) {
            return true;
        }
        if matches!(self.part, Part::Request) {
            if let Some(sent) = line.strip_prefix("> ") {
                let mut words = sent.split(' ');
                if let (Some(method), Some(path), None) =
                    (words.next(), words.next(), self.current.as_ref())
                {
                    self.current = Some(GhRequest {
                        method: method.to_string(),
                        path: path.split(['?', '#']).next().unwrap_or("").to_string(),
                        ..GhRequest::default()
                    });
                }
            } else if let Some(answer) = line.strip_prefix("< HTTP/") {
                if let Some(current) = &mut self.current {
                    current.status = answer.split(' ').nth(1).and_then(|s| s.parse().ok());
                }
                self.part = Part::Headers;
            }
        } else if matches!(self.part, Part::Headers) {
            let header = line.strip_prefix("< ").and_then(|h| h.split_once(": "));
            match (header, &mut self.current) {
                (Some((name, value)), Some(current)) => match name.to_ascii_lowercase().as_str() {
                    "x-ratelimit-remaining" => current.remaining = value.parse().ok(),
                    "x-ratelimit-limit" => current.limit = value.parse().ok(),
                    "x-ratelimit-reset" => current.reset = value.parse().ok(),
                    "x-ratelimit-resource" => current.resource = Some(value.to_string()),
                    _ => {}
                },
                _ => self.part = Part::Rest,
            }
        }
        false
    }

    fn finish(&mut self) {
        self.done.extend(self.current.take());
    }
}

/// Run `gh` with `args` and `token`, its stdin and stdout the caller's, then
/// hand `record` the requests it sent. A `record` that fails is noted on
/// `errors` and changes nothing else: the answer is `gh`'s exit code.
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
        .env("GH_DEBUG", "api")
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut trace = Trace::default();
    if let Some(stderr) = child.stderr.take() {
        let mut stderr = std::io::BufReader::new(stderr);
        let mut line = Vec::new();
        while stderr.read_until(b'\n', &mut line).map_err(failed)? > 0 {
            if trace.take(&line) {
                // A closed stderr must not stop `gh`.
                let _ = errors.write_all(&line);
            }
            line.clear();
        }
    }
    let status = child.wait().map_err(failed)?;
    let _ = errors.write_all(&trace.held);
    trace.finish();
    if !trace.done.is_empty()
        && let Err(error) = record(&trace.done)
    {
        let _ = writeln!(errors, "yard: gh's requests were not recorded: {error}");
    }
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

    /// A stand-in `gh`: what `gh` 2.46 prints under `GH_DEBUG=api`, with a
    /// secret in the query and in both bodies.
    const GH: &str = r#"cat >&2 <<'END'
* Request at 2026-12-29 08:00:00 +0000 UTC
* Request to https://api.github.com/repos/o/r/issues/7?key=SECRET
> POST /repos/o/r/issues/7?key=SECRET HTTP/1.1
> Authorization: token ████

{
  "body": "SECRET"
}

< HTTP/2.0 201 Created
< X-Ratelimit-Limit: 5000
< X-Ratelimit-Remaining: 41
< X-Ratelimit-Reset: 99999
< X-Ratelimit-Resource: core

a plain-text body
* Request at SECRET
> DELETE /SECRET HTTP/1.1
* Request took SECRET
SECRET

* Request took 1ms
a word from gh
END
echo "$GH_TOKEN $GH_DEBUG" > "$1"
exit 3"#;

    #[test]
    fn a_failing_recorder_leaves_gh_alone_and_is_given_no_secret() {
        let ran = crate::testing::temp_path("yard-gh-ran");
        let args = ["-c", GH, "gh", ran.to_str().unwrap()].map(String::from);
        let sent = std::cell::RefCell::new(String::new());
        let mut shown = Vec::new();
        let code = run_gh(Path::new("sh"), &args, "tok", &mut shown, &|requests| {
            *sent.borrow_mut() = serde_json::to_string(requests)?;
            Err(CliError::Service("yardd is down".into()))
        })
        .unwrap();

        assert_eq!(code, 3);
        assert_eq!(std::fs::read_to_string(&ran).unwrap(), "tok api\n");
        assert_eq!(
            String::from_utf8(shown).unwrap(),
            "a word from gh\nyard: gh's requests were not recorded: yardd is down\n"
        );
        assert_eq!(
            sent.into_inner(),
            r#"[{"method":"POST","path":"/repos/o/r/issues/7","status":201,"remaining":41,"limit":5000,"reset":99999,"resource":"core"}]"#
        );
        let _ = std::fs::remove_file(ran);
    }
}
