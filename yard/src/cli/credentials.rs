//! `yard credential`, git's credential helper: it answers git's request for
//! `github.com` with a token from `yardd`, read from the caller's token only when
//! the request uses it.
//!
//! Edit it for: A change to how git is given a token.

use super::*;

/// `yard credential`: read git's request from `input` and answer it through
/// `yardd`. The caller's token is read only for a request that will use it:
/// git sends `store` and `erase` to every helper, and other hosts' requests.
pub(super) fn credential_helper(
    action: &str,
    socket: bool,
    config: Option<&Config>,
    env: &dyn Fn(&str) -> Option<String>,
    held: &dyn Fn() -> Option<String>,
    input: &mut dyn std::io::Read,
) -> Result<Output, CliError> {
    let mut text = String::new();
    input
        .read_to_string(&mut text)
        .map_err(|error| CliError::Usage(format!("reading git's request: {error}")))?;
    let gh_token = |repo: &str| {
        // A GitHub token the caller already holds, for one git process (a
        // tools fetch the worker's runner makes): it asks `yardd` for none,
        // so no `yard` token is in that process.
        if let Some(held) = held().filter(|token| !token.is_empty()) {
            return Ok(held);
        }
        let request = Request {
            command: Command::GhToken(GhTokenArgs {
                repo: repo.to_string(),
                workflows: false,
                read_only: false,
                job: None,
            }),
            stdin: String::new(),
            token: token(config, env)?,
        };
        let ask = |request: &Request| {
            if socket {
                let config = config.ok_or_else(|| {
                    CliError::Usage("credential --socket needs the config: --config".to_string())
                })?;
                server::ask(&config.service.socket, request)
            } else {
                send(config, request)
            }
        };
        credential_token(request, &ask)
    };
    // A held token is for the one repo its process fetches, which need not be
    // served: the skills pack (`docs/design/skills.md`).
    let repos = match held().is_some_and(|token| !token.is_empty()) {
        true => None,
        false => config.map(|config| &config.repos),
    };
    credential(action, &text, repos, &gh_token)
}

fn credential_token(
    mut request: Request,
    ask: &dyn Fn(&Request) -> Result<Output, CliError>,
) -> Result<String, CliError> {
    match ask(&request) {
        Ok(output) => Ok(output.text),
        Err(CliError::Service(message)) if message.contains("role is not named for this repo") => {
            if let Command::GhToken(args) = &mut request.command {
                args.read_only = true;
            }
            Ok(ask(&request)?.text)
        }
        Err(error) => Err(error),
    }
}

/// `YARD_GIT_TOKEN` from the environment, if set: a GitHub token held for
/// one git process.
pub(super) fn env_git_token() -> Option<String> {
    std::env::var("YARD_GIT_TOKEN").ok()
}

/// The caller's token: `YARD_TOKEN` if non-empty, else the file
/// `YARD_TOKEN_FILE` names, else the config's `[client] token_file`, else
/// none. Both are read through `env`, so a test's own lookup, not the
/// process environment, decides. A job on a harness that does not carry its
/// environment is told to name its token file so
/// (`docs/design/harness.md`, section 1).
pub(super) fn token(
    config: Option<&Config>,
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<String>, CliError> {
    if let Some(token) = env("YARD_TOKEN").filter(|token| !token.is_empty()) {
        return Ok(Some(token));
    }
    let named = env("YARD_TOKEN_FILE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let Some(path) = named
        .as_ref()
        .or_else(|| config.and_then(|config| config.client.token_file.as_ref()))
    else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(path)
        .map_err(|error| CliError::Usage(format!("token file {}: {error}", path.display())))?;
    Ok(Some(text.trim().to_string()).filter(|token| !token.is_empty()))
}

/// git's credential helper protocol (`gitcredentials(7)`): for `get` with
/// `protocol=https`, `host=github.com` and a `path` of `owner/name` or
/// `owner/name.git` naming a repo in the config, a token from `gh_token`.
/// Anything else, and `store` and `erase`, get no output, so git falls
/// through and gets no token. With no config (`repos` is `None`), on a host
/// that reaches `yardd` by its URL alone, `yardd` says which repos it has.
pub(crate) fn credential(
    action: &str,
    input: &str,
    repos: Option<&BTreeMap<String, crate::config::Repo>>,
    gh_token: &dyn Fn(&str) -> Result<String, CliError>,
) -> Result<Output, CliError> {
    let nothing = Output {
        value: serde_json::Value::Null,
        text: String::new(),
        code: 0,
        raw: true,
        notes: Vec::new(),
    };
    if action != "get" {
        return Ok(nothing);
    }
    let field = |key: &str| {
        input
            .lines()
            .take_while(|line| !line.is_empty())
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
    };
    if field("protocol") != Some("https") || field("host") != Some("github.com") {
        return Ok(nothing);
    }
    let Some(path) = field("path") else {
        return Ok(nothing);
    };
    let repo = path.strip_suffix(".git").unwrap_or(path);
    let named = repo
        .split_once('/')
        .is_some_and(|(owner, name)| !owner.is_empty() && !name.is_empty() && !name.contains('/'));
    if !named || repos.is_some_and(|repos| !repos.contains_key(repo)) {
        return Ok(nothing);
    }
    let token = gh_token(repo)?;
    Ok(Output {
        text: format!("username=x-access-token\npassword={token}\n"),
        ..nothing
    })
}
