//! `yard find`: one question put to a cheap model that reads yard's records
//! and a clone at main (`docs/design/roles.md`, section 10).
//!
//! Holds: The command: the clone, the finder's run, the check of its quotes,
//! the answer, and the record of each use.
//!
//! Edit it for: What the finder may read or is told, what an answer holds, or
//! `yard find --uses`.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use clap::Args;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Cli, CliError, Command, Output};
use crate::config::Config;
use crate::store::{FindSource, NewFind, Store};
use crate::types::TicketId;

/// The model every find runs on: a cheap one does the reading.
pub const FIND_MODEL: &str = "claude-haiku-5-5";
/// The most an answer prints, in characters.
pub const ANSWER_CHARS: usize = 1500;
const BODY_CHARS: usize = 700;
const QUOTE_CHARS: usize = 160;
const TIME_LIMIT: Duration = Duration::from_secs(180);
const RULING: &str = "Before a ruling, read the quoted lines yourself.";

/// The finder's read-only commands of `yard`.
const YARD_READS: [&str; 4] = ["ticket show", "read", "search", "query"];

#[derive(Debug, Clone, PartialEq, Eq, Args, Serialize, Deserialize)]
pub struct FindArgs {
    /// What to look up, as one quoted question.
    #[arg(required_unless_present = "uses")]
    question: Option<String>,
    /// The ticket the question is about.
    #[arg(long)]
    ticket: Option<TicketId>,
    /// The repo whose clone to read; this directory's by default.
    #[arg(long)]
    repo: Option<String>,
    /// List the recorded uses instead: cost, time, size, and whether the
    /// session then read a source anyway.
    #[arg(long, conflicts_with_all = ["question", "ticket", "repo"])]
    uses: bool,
    /// What the client sends to be recorded once it has its answer.
    #[arg(skip)]
    record: Option<Box<NewFind>>,
    /// The client asks whether it may, before it pays for a finder.
    #[arg(skip)]
    #[serde(default)]
    may: bool,
}

impl FindArgs {
    pub(crate) fn only_reads(&self) -> bool {
        self.record.is_none() && (self.uses || self.may)
    }

    /// Whether this is a question the client answers, before anything is
    /// sent to yardd.
    pub(super) fn asks(&self) -> bool {
        !self.uses && !self.may && self.record.is_none()
    }
}

/// A repository yardd's config names: what a caller with no config of its
/// own, a role, needs to clone it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Known {
    name: String,
    base: String,
    clone: PathBuf,
}

/// The repositories of yardd's config.
pub(super) fn known(config: &Config) -> Vec<Known> {
    config
        .repos
        .iter()
        .map(|(name, repo)| Known {
            name: name.clone(),
            base: repo.base_branch.clone(),
            clone: config.clones.join(name),
        })
        .collect()
}

/// yardd's half: say who may ask and where the repositories are, record a
/// use, or list them.
pub(super) fn stored(store: &Store, repos: &[Known], args: &FindArgs) -> Result<Output, CliError> {
    if let Some(find) = &args.record {
        let id = store.record_find(find)?;
        return Output::new(id, format!("recorded find {id}"));
    }
    if args.may {
        return Output::new(repos, "yes".to_string());
    }
    if !args.uses {
        return Err(CliError::Usage(
            "a question is answered by the yard command you run, not by yardd".to_string(),
        ));
    }
    let finds = store.finds(50)?;
    let text = match finds.is_empty() {
        true => "no finds".to_string(),
        false => finds
            .iter()
            .map(|find| {
                let cost = find.find.cost_micro_usd.map_or("?".to_string(), |cost| {
                    format!("${:.4}", cost as f64 / 1_000_000.0)
                });
                let reread = match find.reread {
                    Some(true) => "read a source again",
                    Some(false) => "did not read a source again",
                    None => "no session log",
                };
                format!(
                    "{} {} {cost} {}ms {} chars, {reread}: {}",
                    find.id,
                    find.by,
                    find.find.ms,
                    find.chars,
                    super::escape(&find.find.question)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
    };
    Output::new(finds, text)
}

/// The client's half: run the finder, then have the use recorded. An answer is printed even when recording it fails.
// Not inlined: its locals would grow `run_in_inner`'s frame.
#[inline(never)]
pub(super) fn ask(
    cli: &Cli,
    args: &FindArgs,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Output, CliError> {
    let config = cli.config.as_deref().map(Config::load).transpose()?;
    let config = config.as_ref();
    let question = args.question.as_deref().unwrap_or_default().trim();
    if question.is_empty() {
        return Err(CliError::Usage("give a question".to_string()));
    }
    let send = |args: FindArgs| {
        let cli = Cli {
            config: cli.config.clone(),
            json: cli.json,
            direct: cli.direct,
            backup: None,
            command: Command::Find(args),
        };
        super::run_in(&cli, env)
    };
    // A caller yardd refuses, a lane's, is refused before anything runs.
    let may = send(FindArgs {
        may: true,
        ..args.clone()
    })?;
    let repos: Vec<Known> = serde_json::from_value(may.value)?;
    let here = std::env::current_dir().map_err(CliError::Exe)?;
    let source = source_with(&here, args.repo.as_deref(), &repos, &|known| {
        let home = std::env::var_os("HOME").ok_or_else(|| {
            CliError::Usage("HOME is not set; set it to create a repository copy".into())
        })?;
        let url = format!("https://github.com/{}.git", known.name);
        copy_for_find(known, Path::new(&home), &url, &|| {
            find_token(config, env, &known.name)
        })
    })?;
    let (scratch, commit) = match &source {
        Some(source) => {
            // A public clone can be read without a login. A private copy needs
            // the same narrowly scoped token again to refresh on later finds.
            let token = find_token(config, env, &source.name).ok();
            let (scratch, commit) = source.at_main_with_token(token.as_deref())?;
            (scratch, Some(commit))
        }
        None => (Scratch::new()?, None),
    };
    let dir = scratch.0.as_path();
    let commit = commit.as_deref();
    let program = config
        .and_then(|config| config.harness.get("claude"))
        .map_or_else(
            || PathBuf::from("claude"),
            |harness| harness.program.clone().into(),
        );
    let started = Instant::now();
    let run = run(
        &program,
        cli.config.as_deref(),
        dir,
        &prompt(question, args.ticket, commit),
    );
    let ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
    let (answer, sources, cost, failed) = match run {
        Ok(reply) => {
            let (answer, sources) = answer(&reply.found, commit.map(|commit| (dir, commit)));
            (answer, sources, reply.cost_micro_usd, false)
        }
        Err(why) => (format!("yard find failed: {why}"), Vec::new(), None, true),
    };
    let find = NewFind {
        session: env("CLAUDE_CODE_SESSION_ID"),
        activation: env("YARD_ACTIVATION").and_then(|id| id.parse().ok()),
        ticket: args.ticket,
        repo: source.map(|source| source.name),
        question: question.to_string(),
        answer: answer.clone(),
        cost_micro_usd: cost,
        ms,
        sources: sources.clone(),
    };
    let recorded = send(FindArgs {
        record: Some(Box::new(find)),
        ..args.clone()
    });
    if failed {
        return Err(CliError::Service(answer));
    }
    let mut output = Output::new(
        serde_json::json!({ "answer": answer, "sources": sources }),
        answer,
    )?;
    if let Err(error) = recorded {
        output
            .notes
            .push(format!("this use was not recorded: {error}"));
    }
    Ok(output)
}

/// The repository a find clones: its name when known, and where it is.
struct Source {
    name: String,
    path: PathBuf,
    main: String,
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Process::new("git")
        .args(["-c", "core.fsync=committed", "-c", "core.fsyncMethod=batch"])
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// The clone `dir` is in when it is `repo`'s (any repo's when none is
/// named), else yardd's clone of `repo`, or of its only repo.
/// `None`: the records alone are read.
fn source_with(
    dir: &Path,
    repo: Option<&str>,
    repos: &[Known],
    copy: &dyn Fn(&Known) -> Result<PathBuf, CliError>,
) -> Result<Option<Source>, CliError> {
    let of = |name: &str| repos.iter().find(|known| known.name == name);
    if let Some(top) = git(dir, &["rev-parse", "--show-toplevel"]) {
        let top = PathBuf::from(top);
        let origin = git(&top, &["remote", "get-url", "origin"]).unwrap_or_default();
        let origin = origin.trim_end_matches('/').trim_end_matches(".git");
        let named = repo.map(str::to_string).or_else(|| {
            let mut parts = origin.rsplit(['/', ':']);
            let name = parts.next()?;
            Some(format!("{}/{name}", parts.next()?))
        });
        let matches = repo.is_none_or(|repo| {
            origin.ends_with(&format!("/{repo}")) || origin.ends_with(&format!(":{repo}"))
        });
        if matches {
            let name = named.unwrap_or_default();
            // Its base branch is the config's: no other is assumed.
            let Some(known) = of(&name) else {
                return Err(CliError::Usage(format!(
                    "no base branch for {}: the config does not name its repository",
                    top.display()
                )));
            };
            return Ok(Some(Source {
                main: known.base.clone(),
                name,
                path: top,
            }));
        }
    }
    let name = repo.map(str::to_string).or_else(|| match repos {
        [only] => Some(only.name.clone()),
        _ => None,
    });
    let Some(name) = name else {
        return Ok(None);
    };
    match of(&name) {
        Some(known) if known.clone.is_dir() => Ok(Some(Source {
            main: known.base.clone(),
            path: known.clone.clone(),
            name,
        })),
        Some(known) => Ok(Some(Source {
            main: known.base.clone(),
            path: copy(known)?,
            name,
        })),
        None => Err(CliError::Usage(format!(
            "repository {name} is not served by yard; add it to yard's configuration first"
        ))),
    }
}

fn copy_for_find(
    known: &Known,
    home: &Path,
    url: &str,
    token: &dyn Fn() -> Result<String, CliError>,
) -> Result<PathBuf, CliError> {
    match public_copy(known, home, url) {
        Ok(path) => Ok(path),
        Err(_) => copy_with_token(known, home, url, Some(&token()?)),
    }
}

/// Create a public copy without consulting the caller's Git credentials.
fn public_copy(known: &Known, home: &Path, url: &str) -> Result<PathBuf, CliError> {
    copy_with_token(known, home, url, None)
}

/// Ask yardd for a token restricted to reading this configured repository.
fn find_token(
    config: Option<&Config>,
    env: &dyn Fn(&str) -> Option<String>,
    repo: &str,
) -> Result<String, CliError> {
    let request = crate::service::server::Request {
        command: Command::GhToken(super::GhTokenArgs {
            repo: repo.to_string(),
            workflows: false,
            read_only: true,
            job: None,
        }),
        stdin: String::new(),
        token: super::token(config, env)?,
    };
    Ok(super::send(config, &request)?.text)
}

/// Supply only Yard's held token through its credential helper, never in a URL or argument.
fn with_token(process: &mut Process, token: &str) -> Result<(), CliError> {
    let binary = std::env::current_exe().map_err(CliError::Exe)?;
    let binary = binary.to_string_lossy().replace('\'', "'\\''");
    process
        .args([
            "-c",
            &format!("credential.helper=!'{binary}' credential"),
            "-c",
            "credential.https://github.com.useHttpPath=true",
        ])
        .env("YARD_GIT_TOKEN", token);
    Ok(())
}

fn copy_with_token(
    known: &Known,
    home: &Path,
    url: &str,
    token: Option<&str>,
) -> Result<PathBuf, CliError> {
    let parts: Vec<_> = known.name.split('/').collect();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || *part == "."
                || *part == ".."
                || part.starts_with('-')
                || !part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        })
    {
        return Err(CliError::Usage(format!(
            "invalid repository name: {}",
            known.name
        )));
    }
    let parent = home.join("clones").join(parts[0]);
    let target = parent.join(parts[1]);
    let failure = |why: &str| {
        CliError::Service(format!(
            "cannot make a copy of {}: {why}. Check the network and access to the repository, including its private contents",
            known.name
        ))
    };
    std::fs::create_dir_all(&parent).map_err(|e| failure(&e.to_string()))?;
    if target.join(".git").exists() {
        return Ok(target);
    }
    if target.exists() {
        return Err(failure(
            "the destination exists but is not a working copy; move it aside and retry",
        ));
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_nanos());
    let temp = parent.join(format!(
        ".yard-find-{}-{nanos}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir(&temp).map_err(|e| failure(&e.to_string()))?;
    let scratch = Scratch(temp);
    let mut process = Process::new("git");
    process.args(["-c", "credential.helper=", "-c", "core.askPass="]);
    if let Some(token) = token {
        with_token(&mut process, token)?;
    }
    let output = process
        .args(["clone", "--", url])
        .arg(&scratch.0)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_ASKPASS")
        .output()
        .map_err(|e| failure(&e.to_string()))?;
    if !output.status.success() {
        return Err(failure(String::from_utf8_lossy(&output.stderr).trim()));
    }
    match std::fs::rename(&scratch.0, &target) {
        Ok(()) => Ok(target),
        Err(_) if target.join(".git").exists() => Ok(target),
        Err(e) => Err(failure(&e.to_string())),
    }
}

/// A directory of this find's own, removed when it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch, CliError> {
        let nanos = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(0, |since| since.as_nanos());
        let path = std::env::temp_dir().join(format!("yard-find-{}-{nanos}", std::process::id()));
        std::fs::create_dir(&path).map_err(CliError::Exe)?;
        Ok(Scratch(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Source {
    /// A clone of this repository at main, and main's commit. Main is
    /// fetched first; without a network the last fetched one is read.
    #[cfg(test)]
    fn at_main(&self) -> Result<(Scratch, String), CliError> {
        self.at_main_with_token(None)
    }

    fn at_main_with_token(&self, token: Option<&str>) -> Result<(Scratch, String), CliError> {
        let failed = |what: &str| CliError::Service(format!("{}: {what}", self.name));
        if let Some(token) = token {
            let mut process = Process::new("git");
            process.args(["-c", "credential.helper=", "-c", "core.askPass="]);
            with_token(&mut process, token)?;
            let _ = process
                .arg("-C")
                .arg(&self.path)
                .args(["fetch", "-q", "origin", &self.main])
                .stdin(Stdio::null())
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env_remove("GIT_CONFIG_COUNT")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .env_remove("GIT_ASKPASS")
                .output();
        } else {
            let _ = git(&self.path, &["fetch", "-q", "origin", &self.main]);
        }
        let commit = [format!("origin/{}", self.main), self.main.clone()]
            .iter()
            .find_map(|name| {
                git(
                    &self.path,
                    &["rev-parse", "--verify", "-q", &format!("{name}^{{commit}}")],
                )
            })
            .ok_or_else(|| {
                failed(&format!(
                    "no commit of {0} to read: neither origin/{0} nor {0} is there",
                    self.main
                ))
            })?;
        let scratch = Scratch::new()?;
        let from = self.path.display().to_string();
        let into = scratch.0.display().to_string();
        git(
            &self.path,
            &["clone", "-q", "--shared", "--no-checkout", &from, &into],
        )
        .ok_or_else(|| failed("cannot clone it"))?;
        git(&scratch.0, &["checkout", "-q", "--detach", &commit])
            .ok_or_else(|| failed("cannot check out main"))?;
        Ok((scratch, commit))
    }
}

fn prompt(question: &str, ticket: Option<TicketId>, commit: Option<&str>) -> String {
    let ticket = ticket.map_or(String::new(), |ticket| {
        format!("The question is about ticket {ticket}: start with `yard ticket show {ticket}`.\n")
    });
    let code = match commit {
        Some(commit) => format!("This directory is a clone of the repository at main ({commit})."),
        None => "There is no clone to read: use yard's records.".to_string(),
    };
    format!(
        "Look up the answer to one question. {code} yard's records (tickets, posts, decisions) \
         are read with `yard ticket show <t>`, `yard read`, `yard search <words>` and `yard query`. \
         Read only. Never guess and never answer from memory: if what you read does not say, set \
         `found` to false.\n\
         `answer` is short, at most 600 characters. `sources` holds the one to four lines it rests \
         on, each with a `quote` copied exactly from one line, and a `ref`: `<path>:<line>` for a \
         file, `t-<n>` for a ticket, `post:<id>` for a post, `decision:<id>` for a decision.\n\
         {ticket}\nQuestion: {question}\n"
    )
}

/// What the finder was asked to report.
#[derive(Debug, Default, Deserialize)]
struct Found {
    found: bool,
    #[serde(default)]
    answer: String,
    #[serde(default)]
    sources: Vec<FindSource>,
}

struct Reply {
    found: Found,
    cost_micro_usd: Option<i64>,
}

/// Run the finder in `dir` with tools that only read: no shell but the
/// `yard` reads, and `YARD_DELEGATED`, so `yard` itself refuses a write.
/// Those reads use the caller's `config`, when it has one.
fn run(program: &Path, config: Option<&Path>, dir: &Path, prompt: &str) -> Result<Reply, String> {
    let schema = serde_json::json!({
        "type": "object",
        "required": ["found", "answer", "sources"],
        "properties": {
            "found": { "type": "boolean" },
            "answer": { "type": "string" },
            "sources": { "type": "array", "items": {
                "type": "object",
                "required": ["ref", "quote"],
                "properties": { "ref": { "type": "string" }, "quote": { "type": "string" } },
            }},
        },
    });
    let mut command = Process::new(program);
    harness::env::clean(harness::Driver::Claude, &mut command);
    command
        .arg("-p")
        .args(["--model", FIND_MODEL, "--restricted", "--strict-mcp-config"])
        .args([
            "--tools",
            "Read,Grep,Glob,Bash",
            "--permission-mode",
            "dontAsk",
        ])
        .args(["--no-session-persistence", "--output-format", "json"])
        .args([
            "--json-schema",
            &schema.to_string(),
            "--allowedTools",
            "Read",
            "Grep",
            "Glob",
        ])
        .args(YARD_READS.map(|read| format!("Bash(yard {read}:*)")))
        .current_dir(dir)
        .env("YARD_DELEGATED", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(config) = config {
        // The child runs in the clone, so the path is made absolute here.
        let config = std::path::absolute(config).map_err(|error| error.to_string())?;
        command.env("YARD_CONFIG", config);
    }
    // The finder is no part of the asking job or session.
    for name in ["YARD_JOB", "YARD_ACTIVATION"] {
        command.env_remove(name);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("{}: {error}", program.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A child that ends without reading says why below.
        let _ = std::io::Write::write_all(&mut stdin, prompt.as_bytes());
    }
    let drain = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_string(&mut text);
            }
            text
        })
    };
    let stdout = drain(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let stderr = drain(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let deadline = Instant::now() + TIME_LIMIT;
    while child
        .try_wait()
        .map_err(|error| error.to_string())?
        .is_none()
    {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("no answer in {}s", TIME_LIMIT.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let stdout = stdout.join().unwrap_or_default();
    let reply: Value = serde_json::from_str(stdout.trim()).map_err(|_| {
        let said = stderr.join().unwrap_or_default();
        let said = said.lines().last().unwrap_or("no output");
        format!("the finder gave no result: {said}")
    })?;
    let found = serde_json::from_value(reply["structured_output"].clone()).map_err(|_| {
        format!(
            "the finder gave no answer: {}",
            reply["subtype"].as_str().unwrap_or("no structured output")
        )
    })?;
    Ok(Reply {
        found,
        cost_micro_usd: reply["total_cost_usd"]
            .as_f64()
            .map(|cost| (cost * 1_000_000.0).round() as i64),
    })
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        None => text.to_string(),
        Some(_) => {
            let kept: String = text.chars().take(chars.saturating_sub(1)).collect();
            format!("{kept}…")
        }
    }
}

/// A file source checked against the clone: its line number put right when
/// the quote is on another line, `None` when the file does not hold it. A
/// ticket, post or decision is passed as it is.
fn checked(source: FindSource, clone: Option<&Path>) -> Option<FindSource> {
    let quote = words(&source.quote);
    if quote.is_empty() {
        return None;
    }
    let record = source.reference.starts_with("post:")
        || source.reference.starts_with("decision:")
        || source.reference.parse::<TicketId>().is_ok();
    if record {
        return Some(FindSource { quote, ..source });
    }
    let (path, line) = source.reference.rsplit_once(':')?;
    let line: usize = line.parse().ok()?;
    let root = clone?.canonicalize().ok()?;
    let path_in = root.join(path).canonicalize().ok()?;
    if !path_in.starts_with(&root) {
        return None;
    }
    let text = std::fs::read_to_string(path_in).ok()?;
    let at = text
        .lines()
        .enumerate()
        .filter(|(_, text)| words(text).contains(&quote))
        .map(|(n, _)| n + 1)
        .min_by_key(|n| n.abs_diff(line))?;
    Some(FindSource {
        reference: format!("{path}:{at}"),
        quote,
    })
}

/// The answer as printed, at most [`ANSWER_CHARS`], and the sources it
/// shows. An answer with no source that stands is "not found".
fn answer(found: &Found, clone: Option<(&Path, &str)>) -> (String, Vec<FindSource>) {
    let sources: Vec<FindSource> = found
        .sources
        .iter()
        .filter_map(|source| checked(source.clone(), clone.map(|(dir, _)| dir)))
        .collect();
    let at = clone.map_or(String::new(), |(_, commit)| {
        format!("Read at main {}. ", &commit[..commit.len().min(12)])
    });
    if !found.found || sources.is_empty() {
        let why = match found.found {
            true => " (the finder's quotes are not in the sources)",
            false => "",
        };
        return (
            format!("not found{why}\n{at}").trim_end().to_string(),
            Vec::new(),
        );
    }
    let footer = format!("\n{at}{RULING}");
    let mut text = cut(found.answer.trim(), BODY_CHARS);
    let mut shown = Vec::new();
    for source in sources {
        let quote = cut(&source.quote, QUOTE_CHARS);
        let line = format!("\n{}: \"{quote}\"", source.reference);
        if (text.chars().count() + line.chars().count() + footer.chars().count()) > ANSWER_CHARS {
            break;
        }
        text.push_str(&line);
        shown.push(source);
    }
    if shown.is_empty() {
        return (format!("not found\n{at}").trim_end().to_string(), shown);
    }
    text.push_str(&footer);
    (text, shown)
}

#[cfg(test)]
mod tests;
