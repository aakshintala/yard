//! An override of a `denied` park under a ratified team decision
//! (`docs/design/identities.md` ticket 18, `docs/design/parks.md`).
//!
//! yardd checks only what it can check exactly, and refuses when it cannot
//! (D-142-1). The rest is policy in parks.md's `denied` row.

use serde_json::{Value, json};

use super::{EventRow, Store, StoreError};
use crate::values::ids::TicketId;

/// The remote every worktree pushes to.
const REMOTE: &str = "origin";

/// The event a role appends when it ran a refused command for the job: `yard
/// unpark --override --decision <D> --ran`; the role that made or ratified
/// `decision` ran the `denied` park's refused `command` for the job, which goes
/// on without running it. `{command, ran, by, decision}`, `ran` what the role
/// ran, when given with `--ran-as`. Appended just before `unparked` in one
/// transaction (identities.md, "A false refusal is overridden by a ratified
/// decision").
pub const OVERRIDE_RAN: &str = "override.ran";

/// The refused command a `denied` park's `seen` records, when the job gave
/// one.
pub fn denied_command(seen: &str) -> Option<&str> {
    seen.lines()
        .find_map(|line| line.strip_prefix("command: "))
        .filter(|command| !command.is_empty() && *command != "not given")
}

/// The park the ticket's record ends in: the last `parked` after the last
/// release.
fn open_park(rows: &[EventRow]) -> Option<&EventRow> {
    let open = rows
        .iter()
        .rposition(|row| crate::values::constants::RELEASES.contains(&row.name.as_str()))
        .map_or(rows, |at| &rows[at + 1..]);
    open.iter().rev().find(|row| row.name == "parked")
}

/// The `denied` park the record ends in, as its `seq` and refused command.
/// The `seq` is the park's identity: a released park followed by a new
/// denial of the same command is another park.
pub fn open_denied_park(rows: &[EventRow]) -> Option<(i64, &str)> {
    let park = open_park(rows).filter(|park| park.payload["reason"] == json!("denied"))?;
    let command = denied_command(park.payload["seen"].as_str().unwrap_or_default())?;
    Some((park.seq, command))
}

/// Whether a `denied` park about to be appended to `rows` with `seen` is
/// the second refusal in a row of one job's command: the last release is
/// an override's `unparked` for the same command, no park came after it,
/// and the one job started since is the job the override's brief went to.
pub fn refused_twice(rows: &[EventRow], seen: &str) -> bool {
    let Some(command) = denied_command(seen) else {
        return false;
    };
    let Some(at) = rows
        .iter()
        .rposition(|row| crate::values::constants::RELEASES.contains(&row.name.as_str()))
    else {
        return false;
    };
    let release = &rows[at];
    let after = &rows[at + 1..];
    let retry = &release.payload["override"];
    retry["command"].as_str() == Some(command)
        && retry["ran"] != json!(true)
        && !after.iter().any(|row| row.name == "parked")
        && started_jobs(after) == 1
}

/// The events that start a job: `job.started` for a job that picks no
/// model, `job.model_picked` for one that does.
pub(super) const JOB_STARTS: [&str; 2] = ["job.started", "job.model_picked"];

/// How many distinct jobs `rows` start.
fn started_jobs(rows: &[EventRow]) -> usize {
    let mut jobs: Vec<&Value> = Vec::new();
    for row in rows
        .iter()
        .filter(|row| JOB_STARTS.contains(&row.name.as_str()))
    {
        let job = &row.payload["job"];
        if !jobs.contains(&job) {
            jobs.push(job);
        }
    }
    jobs.len()
}

/// The override the next job's brief carries: the `unparked` payload's
/// `override`, until a job started since that release has its process
/// running (`handed` holds the ids of jobs with a handle). A job that
/// recorded its start and died before its process ran is started again by
/// the next pass, and its brief still carries the override.
fn pending_override<'a>(rows: &'a [EventRow], handed: &[i64]) -> Option<&'a Value> {
    let at = rows
        .iter()
        .rposition(|row| crate::values::constants::RELEASES.contains(&row.name.as_str()))?;
    let release = &rows[at];
    let started = rows[at + 1..].iter().any(|row| {
        JOB_STARTS.contains(&row.name.as_str())
            && row.payload["job"]
                .as_i64()
                .is_some_and(|job| handed.contains(&job))
    });
    let found = release.payload.get("override")?;
    (!started && found.is_object()).then_some(found)
}

/// The refused command of the `denied` park the record ends in, when its one
/// retry is spent: it parked `denied` again with `refused_twice`. Only
/// `--override --ran` releases it.
pub fn spent_retry(rows: &[EventRow]) -> Option<&str> {
    let park = open_park(rows).filter(|park| {
        park.payload["reason"] == json!("denied") && park.payload["refused_twice"] == json!(true)
    })?;
    denied_command(park.payload["seen"].as_str().unwrap_or_default())
}

/// What yardd knows of a ticket for a `--ran` check.
pub struct RanScope<'a> {
    /// The ticket's repo, `owner/name`.
    pub repo: String,
    /// The branches the ticket's work is on: yard's own and an imported one.
    pub branches: Vec<String>,
    /// The ticket's pull request, once opened.
    pub pr: Option<i64>,
    /// The paths the commits to be pushed change, or why they could not be
    /// read.
    pub pushed: &'a Result<Vec<String>, String>,
}

/// An `--override` request: who, under which decision, and whether the
/// role ran the command itself.
pub struct OverrideRequest<'a> {
    pub by: &'a str,
    pub decision: &'a str,
    pub ran: bool,
    /// What the role actually ran, when it differs from the park's recorded
    /// command (a push from its own clone names a commit by its hash). Kept
    /// as given: yardd checks the recorded command, never this.
    pub ran_as: Option<&'a str>,
    /// The `seq` of the `parked` event whose command and pushed paths were
    /// read, before the transaction. `--ran` is refused unless the ticket's
    /// open park is still that event: a release and a new denial of the same
    /// command in between is another park.
    pub read_park: Option<i64>,
    /// The configured roles: a ratifier must be one.
    pub roles: &'a [&'a str],
}

impl Store {
    /// [`pending_override`] of `ticket`, from its latest release and the job
    /// starts since.
    pub fn pending_override(
        &self,
        ticket: TicketId,
        handed: &[i64],
    ) -> Result<Option<Value>, StoreError> {
        let releases = self.newest_named(ticket, &crate::values::constants::RELEASES, i64::MAX)?;
        let Some(release) = releases.last() else {
            return Ok(None);
        };
        let mut rows = vec![release.clone()];
        rows.extend(self.events_named_between(ticket, &JOB_STARTS, release.seq, i64::MAX)?);
        Ok(pending_override(&rows, handed).cloned())
    }

    /// `yard unpark --override --decision <D>`: release a `denied` park
    /// under a ratified team decision whose text holds the park's recorded
    /// command. Without `ran`, `unparked` carries the override, and the next
    /// job's brief tells the job to run the command once. With `ran`,
    /// `override.ran` records that the role ran it, and the job goes on.
    /// `check` runs inside the transaction; any refusal writes nothing.
    pub fn unpark_override(
        &self,
        ticket: TicketId,
        request: &OverrideRequest<'_>,
        pushed: &Result<Vec<String>, String>,
        check: impl FnOnce() -> Result<(), String>,
    ) -> Result<EventRow, StoreError> {
        let refuse = |reason: String| StoreError::Refused { ticket, reason };
        self.atomically(|| {
            check().map_err(refuse)?;
            let Some(park) = self.open_park_event(ticket)? else {
                return Err(refuse(format!("{ticket} is not parked")));
            };
            let reason = park.payload["reason"].as_str().unwrap_or_default();
            if reason != "denied" {
                return Err(refuse(format!(
                    "{ticket} is parked `{reason}`, not `denied`: an override is for a command \
                     a guard refused"
                )));
            }
            let seen = park.payload["seen"].as_str().unwrap_or_default();
            let Some(command) = denied_command(seen) else {
                return Err(refuse(format!(
                    "{ticket}'s park records no refused command, so no decision can name it"
                )));
            };
            if park.payload["refused_twice"] == json!(true) && !request.ran {
                return Err(refuse(format!(
                    "`{command}` was refused twice in a row: the one retry is spent. A role \
                     that made or ratified the decision may run it and record \
                     `--override --ran`, or the park goes to the owner"
                )));
            }
            let decision = self.override_decision(ticket, request, command)?;
            let name = decision.name();
            let mut payload = json!({ "by": request.by, "ruling": name });
            if request.ran {
                let ran_by = [
                    decision.decided_by.as_deref(),
                    decision.ratified_by.as_deref(),
                ];
                if !ran_by.contains(&Some(request.by)) {
                    return Err(refuse(format!(
                        "{} neither made nor ratified {name}: only the role that made it or the \
                         one that ratified it runs the command",
                        request.by
                    )));
                }
                // The commits were read for the park that was open then; a
                // park that changed since is checked against paths read for
                // another one.
                if pushed.is_ok() && request.read_park != Some(park.seq) {
                    return Err(refuse(format!(
                        "{ticket}'s park changed while its commits were read: run \
                         `--override --ran` again"
                    )));
                }
                ran_allowed(command, &self.ran_scope(ticket, pushed)?).map_err(refuse)?;
                let mut ran = json!({ "command": command, "by": request.by, "decision": name });
                if let Some(actual) = request.ran_as {
                    ran["ran"] = json!(actual);
                }
                self.append_event(ticket, OVERRIDE_RAN, &ran)?;
            }
            // The next job's brief reads this: to run the command once, or,
            // after `--ran`, that a role already did.
            payload["override"] = json!({
                "decision": name,
                "command": command,
                "text": decision.text,
                "decided_by": decision.decided_by,
                "ratified_by": decision.ratified_by,
                "ran": request.ran,
                "ran_by": request.ran.then_some(request.by),
                "ran_as": request.ran_as.filter(|_| request.ran),
            });
            self.append_event(ticket, crate::values::constants::UNPARKED, &payload)
        })
    }

    /// The ticket's repo, branches and pull request, for [`ran_allowed`].
    fn ran_scope<'a>(
        &self,
        ticket: TicketId,
        pushed: &'a Result<Vec<String>, String>,
    ) -> Result<RanScope<'a>, StoreError> {
        let found = self.ticket(ticket)?;
        let mut branches = vec![format!("yard/{ticket}")];
        branches.extend(found.branch.clone());
        let pr = self
            .last_event_named(ticket, "open_pr.done")?
            .and_then(|payload| payload["pr"].as_i64());
        Ok(RanScope {
            repo: found.repo,
            branches,
            pr,
            pushed,
        })
    }

    /// The decision an override names, checked: on this ticket, a team
    /// decision ratified by a role other than the one that made it, not
    /// retracted, and its text holding `command` byte for byte.
    fn override_decision(
        &self,
        ticket: TicketId,
        request: &OverrideRequest<'_>,
        command: &str,
    ) -> Result<super::Decision, StoreError> {
        let refuse = |reason: String| StoreError::Refused { ticket, reason };
        let name = request.decision;
        let own = format!("D-{}-", ticket.0);
        let Some(n) = name.strip_prefix(&own).and_then(|n| n.parse::<i64>().ok()) else {
            return Err(refuse(format!(
                "{name} is not a decision on {ticket}: a decision covers a refusal on its own \
                 ticket, named D-{}-<n>",
                ticket.0
            )));
        };
        let Some(mut decision) = self.decisions(ticket)?.into_iter().find(|d| d.n == n) else {
            return Err(refuse(format!("{ticket} has no decision {name}")));
        };
        let post_id: Option<i64> = self.conn.query_row(
            "SELECT post FROM decisions WHERE ticket_id = ?1 AND n = ?2",
            rusqlite::params![ticket.0, n],
            |row| row.get(0),
        )?;
        if let Some(post_id) = post_id {
            let post = self.post(post_id)?;
            let posted_major: bool = self.conn.query_row(
                "SELECT COALESCE(major, 0) AND NOT promoted FROM posts WHERE id = ?1",
                [post_id],
                |row| row.get(0),
            )?;
            if !posted_major {
                return Err(refuse(format!("{name} was not posted as a major decision")));
            }
            if self.decision_standing(&post)? != super::DecisionStanding::Stands {
                return Err(refuse(format!(
                    "{name} is not a standing ratified decision"
                )));
            }
            let objected: bool = self.conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM posts WHERE topic = ?1 AND verdict = 'objection')",
                [post_id],
                |row| row.get(0),
            )?;
            if objected {
                return Err(refuse(format!("{name} was objected to")));
            }
            let ratifier = self.ratifier_of(post_id)?;
            if ratifier.as_deref() != Some(post.addressee.as_str()) {
                return Err(refuse(format!("{name} was not ratified by its addressee")));
            }
            decision.ratified_by = ratifier;
        } else if decision.kind != super::DecisionKind::Team {
            return Err(refuse(format!(
                "{name} is not a team decision: an override needs one a second role ratified"
            )));
        }
        if decision.retracted_at.is_some() {
            return Err(refuse(format!("{name} was retracted")));
        }
        let Some(decided_by) = decision.decided_by.as_deref() else {
            return Err(refuse(format!("{name} records no role that made it")));
        };
        let Some(ratified_by) = decision.ratified_by.as_deref() else {
            return Err(refuse(format!(
                "{name} is not ratified: a role other than {decided_by} ratifies it first"
            )));
        };
        if ratified_by == decided_by {
            return Err(refuse(format!(
                "{name} was ratified by {decided_by}, the role that made it: a second role \
                 ratifies it"
            )));
        }
        for (what, role) in [("made", decided_by), ("ratified", ratified_by)] {
            if !request.roles.contains(&role) {
                return Err(refuse(format!(
                    "{name} was {what} by {role}, which is not a role: a lane never decides or \
                     ratifies"
                )));
            }
        }
        if !decision.text.contains(command) {
            return Err(refuse(format!(
                "{name}'s text does not hold the refused command byte for byte: `{command}`"
            )));
        }
        Ok(decision)
    }
}

/// Whether a role may have run `command` for the job, as far as yardd can
/// check (D-142-1, part 4): one simple command, then a `git push` of the
/// ticket's branch or wip ref that is not forced and changes no workflow
/// file, or `gh pr create|ready|comment` on the ticket's own branch or pull
/// request in its repo. Everything else is refused.
pub fn ran_allowed(command: &str, scope: &RanScope<'_>) -> Result<(), String> {
    const COMPOUND: [&str; 11] = ["&&", "||", ";", "|", "&", "`", "$(", ">", "<", "\n", "\r"];
    if let Some(found) = COMPOUND.iter().find(|mark| command.contains(*mark)) {
        return Err(format!(
            "`{command}` is not one simple command (it holds `{}`): yardd checks only a \
             simple command",
            found.escape_debug()
        ));
    }
    let words = split_words(command)?;
    if words.iter().any(|word| word == "cd") {
        return Err(format!(
            "`{command}` changes directory: yardd checks only a simple command"
        ));
    }
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["git", "push", rest @ ..] => push_allowed(rest, scope),
        [
            "gh",
            "pr",
            kind @ ("create" | "ready" | "comment"),
            rest @ ..,
        ] => gh_allowed(kind, rest, scope),
        _ => Err(format!(
            "`{command}` is not a command yardd lets a role record as run: only a `git push` of \
             the ticket's branch and `gh pr create`, `ready` or `comment` on its pull request. \
             Move the park to the owner"
        )),
    }
}

/// The only `git push` options yardd interprets, spelled exactly: git also
/// reads a shortened long option and joined short ones, and an option it
/// does not list can add a ref (`--follow-tags`, `--recurse-submodules`), a
/// remote (`--repo`) or a force. Any other is refused.
const PUSH_OPTIONS: [&str; 8] = [
    "-u",
    "--set-upstream",
    "-q",
    "--quiet",
    "-v",
    "--verbose",
    "--porcelain",
    "--no-recurse-submodules",
];

/// A `git push`'s remote and refspec, when its arguments hold exactly those
/// two words and no option but [`PUSH_OPTIONS`].
fn push_parts<'a>(args: &[&'a str]) -> Result<(&'a str, &'a str), String> {
    let mut positional = Vec::new();
    for arg in args {
        match *arg {
            flag if flag.starts_with('-') => {
                if !PUSH_OPTIONS.contains(&flag) {
                    return Err(format!(
                        "`git push {flag}` is refused: yardd records a push with only {}, spelled \
                         exactly, so no forced, mirroring, deleting, wholesale, tag-following or \
                         submodule push",
                        PUSH_OPTIONS.join(", ")
                    ));
                }
            }
            word => positional.push(word),
        }
    }
    match positional.as_slice() {
        [remote, refspec] => Ok((remote, refspec)),
        _ => Err(
            "a push records only with a remote and exactly one refspec, `git push origin <src>:<branch>`"
                .to_string(),
        ),
    }
}

/// The source of the refspec of a `git push` `command` that [`ran_allowed`]
/// would read the commits of, with the words it checks: `None` for anything
/// else, which that check refuses or has no commits to read.
pub fn pushed_source(command: &str) -> Option<String> {
    let words = split_words(command).ok()?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let ["git", "push", rest @ ..] = words.as_slice() else {
        return None;
    };
    let (_, refspec) = push_parts(rest).ok()?;
    let source = refspec
        .split_once(':')
        .map_or(refspec, |(source, _)| source);
    Some(source.to_string())
}

/// A `git push`'s arguments: `origin` and one refspec to the ticket's branch
/// or wip ref, no option [`PUSH_OPTIONS`] leaves out, and no workflow file in
/// the commits it pushes.
fn push_allowed(args: &[&str], scope: &RanScope<'_>) -> Result<(), String> {
    let (remote, refspec) = push_parts(args)?;
    if remote != REMOTE {
        return Err(format!(
            "the push is to `{remote}`, not the ticket's repo's remote `{REMOTE}`"
        ));
    }
    if refspec.starts_with('+') {
        return Err(format!("`{refspec}` is a forced refspec"));
    }
    let (source, target) = refspec.split_once(':').unwrap_or((refspec, refspec));
    if source.is_empty() {
        return Err(format!("`{refspec}` deletes the remote ref"));
    }
    let target = target.strip_prefix("refs/heads/").unwrap_or(target);
    let allowed = scope
        .branches
        .iter()
        .any(|branch| target == branch || target == crate::values::git::wip_ref(branch));
    if !allowed {
        return Err(format!(
            "the push is to `{target}`, not the ticket's branch ({}) or its wip ref",
            scope.branches.join(", ")
        ));
    }
    match scope.pushed {
        Err(error) => Err(format!(
            "yardd could not read the commits to be pushed, so cannot check them for a \
             workflow file: {error}"
        )),
        Ok(paths) => match paths
            .iter()
            .find(|path| path.starts_with(".github/workflows/"))
        {
            Some(path) => Err(format!(
                "the commits to be pushed change `{path}`: a workflow edit is not a role's to push"
            )),
            None => Ok(()),
        },
    }
}

/// The `gh pr` options that take a value, spelled exactly: gh reads
/// `-Hvalue`, `-H=value` and clusters (`-dRrepo`), which yardd does not
/// interpret, so an attached value is refused.
const GH_VALUE_FLAGS: [&str; 25] = [
    "-b",
    "--body",
    "-F",
    "--body-file",
    "-R",
    "--repo",
    "-t",
    "--title",
    "-B",
    "--base",
    "-H",
    "--head",
    "-a",
    "--assignee",
    "-l",
    "--label",
    "-m",
    "--milestone",
    "-p",
    "--project",
    "-r",
    "--reviewer",
    "-T",
    "--template",
    "--recover",
];

/// The `gh pr create|ready|comment` options that take no value.
const GH_BOOL_FLAGS: [&str; 8] = [
    "-d",
    "--draft",
    "--fill",
    "--fill-first",
    "--no-maintainer-edit",
    "--edit-last",
    "--create-if-none",
    "--undo",
];

/// A `gh pr create|ready|comment`'s arguments: `--repo` naming the ticket's
/// repo, and the ticket's branch (`create --head`) or pull request. An option
/// yardd cannot read exactly is refused.
fn gh_allowed(kind: &str, args: &[&str], scope: &RanScope<'_>) -> Result<(), String> {
    let mut flags: Vec<(&str, &str)> = Vec::new();
    let mut positional = Vec::new();
    let mut at = 0;
    while at < args.len() {
        let arg = args[at];
        let long = arg
            .split_once('=')
            .filter(|(flag, _)| flag.starts_with("--") && GH_VALUE_FLAGS.contains(flag));
        if let Some((flag, value)) = long {
            flags.push((flag, value));
        } else if GH_VALUE_FLAGS.contains(&arg) {
            let value = args
                .get(at + 1)
                .ok_or_else(|| format!("`{arg}` is given no value"))?;
            flags.push((arg, value));
            at += 1;
        } else if arg.starts_with('-') && arg.len() > 1 && !GH_BOOL_FLAGS.contains(&arg) {
            return Err(format!(
                "`gh pr {kind} {arg}` is refused: yardd reads only the options of `gh pr {kind}` \
                 spelled exactly, `--flag value` or `--flag=value`, never one with its value \
                 joined to a short flag or a cluster of short flags"
            ));
        } else if !arg.starts_with('-') || arg.len() == 1 {
            positional.push(arg);
        }
        at += 1;
    }
    let named = |names: [&'static str; 2]| -> Vec<&str> {
        flags
            .iter()
            .filter(|(flag, _)| names.contains(flag))
            .map(|(_, value)| *value)
            .collect()
    };
    let repos = named(["-R", "--repo"]);
    if repos.is_empty() {
        // Without it, gh takes the repository of the role's directory or
        // `GH_REPO`, which yardd cannot see.
        return Err(format!(
            "`gh pr {kind}` records only with `--repo {}`: run from outside the worktree, it \
             would otherwise act on the repository of the role's own directory",
            scope.repo
        ));
    }
    for repo in repos {
        if repo != scope.repo {
            return Err(format!(
                "`--repo {repo}` is not the ticket's repo `{}`",
                scope.repo
            ));
        }
    }
    let own_branch = |branch: &str| scope.branches.iter().any(|own| own == branch);
    if kind == "create" {
        let heads = named(["-H", "--head"]);
        return match heads.as_slice() {
            [head] if own_branch(head) => Ok(()),
            [head] => Err(format!("`--head {head}` is not the ticket's branch")),
            _ => Err(
                "`gh pr create` records only with `--head <the ticket's branch>`: run from \
                 outside the worktree, it would otherwise take another branch"
                    .to_string(),
            ),
        };
    }
    let [target] = positional.as_slice() else {
        return Err(format!(
            "`gh pr {kind}` records only with the ticket's pull request named once: run from \
             outside the worktree, it would otherwise take another"
        ));
    };
    let number = target.trim_start_matches('#').parse::<i64>().ok();
    let ours = own_branch(target) || (number.is_some() && number == scope.pr);
    match ours {
        true => Ok(()),
        false => Err(format!(
            "`{target}` is not the ticket's pull request or branch"
        )),
    }
}

/// A command's words as a POSIX shell splits them, quotes removed. Refused
/// where the shell would build the arguments from something yardd cannot
/// see: a variable or command substitution, a tilde, a glob, a brace list,
/// history expansion, a comment or a subshell, outside single quotes; an
/// unclosed quote or a trailing backslash.
fn split_words(command: &str) -> Result<Vec<String>, String> {
    let open = || format!("`{command}` has an unclosed quote or a trailing backslash");
    let expands = |what: char| {
        format!(
            "`{command}` holds `{what}` outside single quotes, which the shell expands into \
             arguments yardd cannot check: write the words out, or quote them with single quotes"
        )
    };
    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next().ok_or_else(open)? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next().ok_or_else(open)? {
                        '"' => break,
                        // Inside double quotes a backslash escapes only these.
                        '\\' => match chars.next().ok_or_else(open)? {
                            c @ ('$' | '`' | '"' | '\\') => word.push(c),
                            c => {
                                word.push('\\');
                                word.push(c);
                            }
                        },
                        c @ ('$' | '`' | '!') => return Err(expands(c)),
                        c => word.push(c),
                    }
                }
            }
            '\\' => {
                started = true;
                word.push(chars.next().ok_or_else(open)?);
            }
            c if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c @ ('$' | '`' | '~' | '*' | '?' | '[' | '{' | '(' | ')' | '!') => {
                return Err(expands(c));
            }
            '#' if !started => return Err(expands('#')),
            c => {
                started = true;
                word.push(c);
            }
        }
    }
    if started {
        words.push(word);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::store::DecisionKind;
    use crate::store::testing::{store, ticket};

    const PUSH: &str = "git push origin HEAD:yard/t-1";
    const ROLES: [&str; 3] = ["surveyor", "flywheel", "switchyard"];

    fn seen(command: &str) -> String {
        format!(
            "the build job says a guard refused a command it needs: x\ncommand: {command}\n\
             cwd: /lanes/t-1\nrefused: Bash(git push:*) is not allowed\nhost: mac\njob: 3"
        )
    }

    fn park(store: &Store, id: TicketId, command: &str) -> EventRow {
        let payload = json!({"step": "build", "reason": "denied", "seen": seen(command)});
        store.append_event(id, "parked", &payload).unwrap()
    }

    fn decide(store: &Store, id: TicketId, text: &str, by: &str, ratified: Option<&str>) -> String {
        store
            .record_decision(id, DecisionKind::Team, text, None, Some(by), ratified)
            .unwrap()
            .name()
    }

    fn request<'a>(by: &'a str, decision: &'a str, ran: bool) -> OverrideRequest<'a> {
        OverrideRequest {
            by,
            decision,
            ran,
            ran_as: None,
            read_park: None,
            roles: &ROLES,
        }
    }

    /// A `--ran` request read for the park the ticket's record ends in.
    fn ran_request<'a>(
        store: &Store,
        id: TicketId,
        by: &'a str,
        decision: &'a str,
    ) -> OverrideRequest<'a> {
        let mut request = request(by, decision, true);
        let rows = store.events(id).unwrap();
        request.read_park = open_denied_park(&rows).map(|(seq, _)| seq);
        request
    }

    fn clean() -> Result<Vec<String>, String> {
        Ok(vec!["src/lib.rs".to_string()])
    }

    fn refusal(result: Result<EventRow, StoreError>) -> String {
        match result {
            Err(StoreError::Refused { reason, .. }) => reason,
            other => panic!("not refused: {other:?}"),
        }
    }

    fn ruled(text: &str) -> String {
        format!("The guard is wrong to refuse a push of the ticket's own branch: {text}")
    }

    #[test]
    fn ran_scope_reads_only_the_latest_pr_without_loading_history() {
        let (mut store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .append_event(id, "open_pr.done", &json!({"pr": 12}))
            .unwrap();
        for _ in 0..100 {
            store.append_event(id, "padding", &json!({})).unwrap();
        }
        store
            .append_event(id, "open_pr.done", &json!({"pr": 34}))
            .unwrap();
        let pushed = clean();
        let operation = crate::store::testing::count_operation(&mut store);
        assert_eq!(store.ran_scope(id, &pushed).unwrap().pr, Some(34));
        assert!(operation.taken().event_rows <= 2);
    }

    #[test]
    fn an_override_is_refused_naming_what_is_missing() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        park(&store, id, PUSH);
        let ok = || Ok(());
        let unratified = decide(&store, id, &ruled(PUSH), "surveyor", None);
        let own = decide(&store, id, &ruled(PUSH), "surveyor", Some("surveyor"));
        let lane = decide(&store, id, &ruled(PUSH), "surveyor", Some("lane:t-1"));
        // One byte off: a second space.
        let off = decide(
            &store,
            id,
            &ruled("git push  origin HEAD:yard/t-1"),
            "surveyor",
            Some("flywheel"),
        );
        let elsewhere = decide(&store, other, &ruled(PUSH), "surveyor", Some("flywheel"));
        let cases = [
            ("D-1-9", "has no decision D-1-9"),
            (unratified.as_str(), "is not ratified"),
            (own.as_str(), "ratified by surveyor, the role that made it"),
            (lane.as_str(), "which is not a role"),
            (
                off.as_str(),
                "does not hold the refused command byte for byte",
            ),
            (elsewhere.as_str(), "is not a decision on t-1"),
        ];
        for (decision, why) in cases {
            let reason = refusal(store.unpark_override(
                id,
                &request("flywheel", decision, false),
                &clean(),
                ok,
            ));
            assert!(reason.contains(why), "{decision}: {reason}");
        }
        assert!(
            store
                .events(id)
                .unwrap()
                .iter()
                .all(|row| row.name != "unparked")
        );
    }

    #[test]
    fn an_override_of_a_park_that_is_not_denied_is_refused() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let payload = json!({"step": "build", "reason": "job_failed", "seen": seen(PUSH)});
        store.append_event(id, "parked", &payload).unwrap();
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        let reason = refusal(store.unpark_override(
            id,
            &request("flywheel", &name, false),
            &clean(),
            || Ok(()),
        ));
        assert!(reason.contains("not `denied`"), "{reason}");
    }

    /// The accepted override, the retry's brief, the second refusal, a
    /// plain override then refused, and `--ran` by the decider.
    #[test]
    fn an_override_retries_once_then_takes_only_a_ran() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, PUSH);
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        let row = store
            .unpark_override(id, &request("flywheel", &name, false), &clean(), || Ok(()))
            .unwrap();
        assert_eq!(row.name, "unparked");
        assert_eq!(row.payload["ruling"], json!(name));
        assert_eq!(row.payload["override"]["command"], json!(PUSH));
        assert_eq!(row.payload["override"]["ratified_by"], json!("flywheel"));
        let rows = store.events(id).unwrap();
        assert_eq!(
            pending_override(&rows, &[]).unwrap()["decision"],
            json!(name)
        );
        store
            .append_event(id, "job.started", &json!({"job": 4, "revision": 1}))
            .unwrap();
        assert_eq!(pending_override(&store.events(id).unwrap(), &[4]), None);
        // The retry is refused too.
        let again = park(&store, id, PUSH);
        assert_eq!(again.payload["refused_twice"], json!(true));
        let reason = refusal(store.unpark_override(
            id,
            &request("flywheel", &name, false),
            &clean(),
            || Ok(()),
        ));
        assert!(reason.contains("the one retry is spent"), "{reason}");
        // A third role may not record it as run; the decider may.
        let reason = refusal(store.unpark_override(
            id,
            &ran_request(&store, id, "switchyard", &name),
            &clean(),
            || Ok(()),
        ));
        assert!(reason.contains("neither made nor ratified"), "{reason}");
        let mut ran_req = ran_request(&store, id, "surveyor", &name);
        let own_clone = "git push origin 0123abc:yard/t-1";
        ran_req.ran_as = Some(own_clone);
        let row = store
            .unpark_override(id, &ran_req, &clean(), || Ok(()))
            .unwrap();
        assert_eq!(row.payload["ruling"], json!(name));
        assert_eq!(row.payload["by"], json!("surveyor"));
        let rows = store.events(id).unwrap();
        let ran = &rows[rows.len() - 2];
        assert_eq!(ran.name, OVERRIDE_RAN);
        assert_eq!(
            ran.payload,
            json!({"command": PUSH, "ran": own_clone, "by": "surveyor", "decision": name})
        );
        // The next brief is told a role ran it, and by what: the job goes
        // on, and never runs the command itself.
        let told = pending_override(&rows, &[]).unwrap();
        assert_eq!(told["ran"], json!(true));
        assert_eq!(told["ran_by"], json!("surveyor"));
        assert_eq!(told["ran_as"], json!(own_clone));
        assert_eq!(told["command"], json!(PUSH));
    }

    /// A job told a role ran its command, and refused the same command
    /// again, has had no retry: that is a first refusal, not `refused_twice`.
    #[test]
    fn a_job_after_ran_refused_again_is_a_first_refusal() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, PUSH);
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        store
            .unpark_override(
                id,
                &ran_request(&store, id, "surveyor", &name),
                &clean(),
                || Ok(()),
            )
            .unwrap();
        store
            .append_event(id, "job.model_picked", &json!({"job": 4, "model": "m"}))
            .unwrap();
        let again = park(&store, id, PUSH);
        assert_eq!(again.payload.get("refused_twice"), None);
    }

    /// A model job records `job.model_picked` as its start, not
    /// `job.started`: the retry's refusal is still the second in a row.
    #[test]
    fn a_model_job_start_is_a_job_start() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, PUSH);
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        let row = store
            .unpark_override(id, &request("flywheel", &name, false), &clean(), || Ok(()))
            .unwrap();
        assert_eq!(row.name, "unparked");
        let rows = store.events(id).unwrap();
        assert!(pending_override(&rows, &[]).is_some());
        store
            .append_event(id, "job.model_picked", &json!({"job": 4, "model": "m"}))
            .unwrap();
        // The brief's instruction is spent once the job started.
        assert_eq!(pending_override(&store.events(id).unwrap(), &[4]), None);
        let again = park(&store, id, PUSH);
        assert_eq!(again.payload["refused_twice"], json!(true));
        let reason = refusal(store.unpark_override(
            id,
            &request("flywheel", &name, false),
            &clean(),
            || Ok(()),
        ));
        assert!(reason.contains("the one retry is spent"), "{reason}");
    }

    /// A later job refused the same command is a first refusal again, and
    /// the same decision covers it on this ticket.
    #[test]
    fn a_decision_is_reused_on_its_ticket_for_a_later_job() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, PUSH);
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        let retry = request("flywheel", &name, false);
        store
            .unpark_override(id, &retry, &clean(), || Ok(()))
            .unwrap();
        for job in [4, 5] {
            store
                .append_event(id, "job.started", &json!({"job": job, "revision": 1}))
                .unwrap();
        }
        let later = park(&store, id, PUSH);
        assert_eq!(later.payload.get("refused_twice"), None);
        store
            .unpark_override(id, &retry, &clean(), || Ok(()))
            .unwrap();
    }

    #[test]
    fn ran_is_refused_for_a_command_outside_the_listed_kinds() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let merge = "gh pr merge 7 --squash";
        park(&store, id, merge);
        let name = decide(&store, id, &ruled(merge), "surveyor", Some("flywheel"));
        let ran = ran_request(&store, id, "surveyor", &name);
        let reason = refusal(store.unpark_override(id, &ran, &clean(), || Ok(())));
        assert!(reason.contains("Move the park to the owner"), "{reason}");
    }

    /// A park refused twice is released by `--override --ran` or the owner,
    /// not by a role's bare unpark or unpark with a ruling.
    #[test]
    fn a_spent_retry_park_is_released_by_no_plain_role_unpark() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, PUSH);
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        store
            .unpark_override(id, &request("flywheel", &name, false), &clean(), || Ok(()))
            .unwrap();
        store
            .append_event(id, "job.started", &json!({"job": 4, "revision": 1}))
            .unwrap();
        park(&store, id, PUSH);
        let reason = refusal(store.unpark_why(id, "flywheel", false, Some("r"), || Ok(())));
        assert!(reason.contains("one retry"), "{reason}");
        let ruling = store.unpark_with_ruling(
            id,
            DecisionKind::Role,
            "flywheel",
            "run it again",
            None,
            None,
            false,
            None,
            || Ok(()),
        );
        match ruling {
            Err(StoreError::Refused { reason, .. }) => {
                assert!(reason.contains("one retry"), "{reason}");
            }
            other => panic!("not refused: {other:?}"),
        }
        assert!(
            store
                .events(id)
                .unwrap()
                .iter()
                .filter(|row| row.name == "unparked")
                .count()
                == 1
        );
        // The owner's own unpark, once the park is theirs, still works.
        store.unpark(id, crate::store::OWNER, || Ok(())).unwrap();
    }

    /// The commits were read for one park. A release and a new denial of the
    /// same command in between makes another park: the read is stale.
    #[test]
    fn a_ran_is_refused_when_the_park_was_released_and_denied_again_since_its_commits_were_read() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let a = park(&store, id, PUSH);
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        let mut ran = request("surveyor", &name, true);
        ran.read_park = Some(a.seq);
        // Another role releases A, and the same command is refused again.
        store
            .unpark_why(id, "flywheel", false, Some("r"), || Ok(()))
            .unwrap();
        let b = park(&store, id, PUSH);
        assert_ne!(a.seq, b.seq);
        let reason = refusal(store.unpark_override(id, &ran, &clean(), || Ok(())));
        assert!(
            reason.contains("park changed while its commits were read"),
            "{reason}"
        );
        assert!(
            store
                .events(id)
                .unwrap()
                .iter()
                .all(|row| row.name != OVERRIDE_RAN)
        );
        ran.read_park = Some(b.seq);
        store
            .unpark_override(id, &ran, &clean(), || Ok(()))
            .unwrap();
    }

    /// A job that recorded its start and died before its process ran is
    /// started again with the override in its brief.
    #[test]
    fn the_override_is_pending_until_the_started_jobs_process_ran() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        park(&store, id, PUSH);
        let name = decide(&store, id, &ruled(PUSH), "surveyor", Some("flywheel"));
        store
            .unpark_override(id, &request("flywheel", &name, false), &clean(), || Ok(()))
            .unwrap();
        store
            .append_event(id, "job.model_picked", &json!({"job": 4, "model": "m"}))
            .unwrap();
        let rows = store.events(id).unwrap();
        assert!(pending_override(&rows, &[]).is_some());
        assert!(pending_override(&rows, &[3]).is_some());
        assert_eq!(pending_override(&rows, &[4]), None);
    }

    fn scope(pushed: &Result<Vec<String>, String>) -> RanScope<'_> {
        RanScope {
            repo: "example/widgets".to_string(),
            branches: vec!["yard/t-1".to_string()],
            pr: Some(7),
            pushed,
        }
    }

    #[test]
    fn the_source_of_a_recorded_push_is_the_commit_yardd_reads() {
        for (command, source) in [
            (PUSH, Some("HEAD")),
            (
                "git push -u origin abc123:refs/heads/yard/t-1",
                Some("abc123"),
            ),
            ("git push origin yard/t-1", Some("yard/t-1")),
            ("git push --force origin HEAD:yard/t-1", None),
            ("git push origin", None),
            ("gh pr ready 7 -R example/widgets", None),
            ("git status", None),
        ] {
            assert_eq!(pushed_source(command).as_deref(), source, "{command}");
        }
    }

    #[test]
    fn ran_allows_only_what_yardd_can_check() {
        let clean = clean();
        let workflow = Ok(vec![".github/workflows/ci.yml".to_string()]);
        let unread = Err("no worktree".to_string());
        let allowed = [
            PUSH,
            "git push origin yard/t-1",
            "git push -u origin abc123:refs/heads/yard/t-1",
            "git push origin abc123:refs/yard/wip/yard/t-1",
            "git push --porcelain origin HEAD:yard/t-1",
            "gh pr ready 7 -R example/widgets",
            "gh pr comment 7 --repo example/widgets --body 'done, see the log'",
            "gh pr comment yard/t-1 -R example/widgets --body-file /tmp/body.md",
            "gh pr comment 7 -R example/widgets --body 'costs $5, see #3'",
            "gh pr comment 7 -R example/widgets --body \"it's \\\"done\\\"\"",
            "gh pr create -R example/widgets --head yard/t-1 --title 'T' --body-file /tmp/b.md",
        ];
        for command in allowed {
            let result = ran_allowed(command, &scope(&clean));
            assert_eq!(result, Ok(()), "{command}");
        }
        let refused = [
            (
                "git push origin HEAD:yard/t-1 && echo ok",
                "not one simple command",
            ),
            ("gh pr comment 7 --body 'a; b'", "not one simple command"),
            ("cd /lanes/t-1 && git push", "not one simple command"),
            (
                "git push origin $(git rev-parse HEAD):yard/t-1",
                "not one simple command",
            ),
            (
                "git push origin HEAD:yard/t-1 > /dev/null",
                "not one simple command",
            ),
            (
                "git push -f origin HEAD:yard/t-1",
                "`git push -f` is refused",
            ),
            (
                "git push --force-with-lease origin HEAD:yard/t-1",
                "is refused",
            ),
            ("git push origin +HEAD:yard/t-1", "forced refspec"),
            ("git push --mirror origin HEAD:yard/t-1", "is refused"),
            ("git push --delete origin HEAD:yard/t-1", "is refused"),
            ("git push --all origin HEAD:yard/t-1", "is refused"),
            ("git push --tags origin HEAD:yard/t-1", "is refused"),
            ("git push --force origin HEAD:yard/t-1", "is refused"),
            // Git reads a shortened long option and a joined short one.
            ("git push --forc origin HEAD:yard/t-1", "is refused"),
            ("git push --force-w origin HEAD:yard/t-1", "is refused"),
            ("git push -fu origin HEAD:yard/t-1", "is refused"),
            ("git push --repo=other origin HEAD:yard/t-1", "is refused"),
            ("git push origin :yard/t-1", "deletes the remote ref"),
            ("git push origin HEAD:main", "not the ticket's branch"),
            (
                "git push upstream HEAD:yard/t-1",
                "not the ticket's repo's remote",
            ),
            (
                "git push origin HEAD:yard/t-1 HEAD:yard/t-2",
                "exactly one refspec",
            ),
            (
                "git -C /lanes/t-1 push origin HEAD:yard/t-1",
                "not a command yardd lets",
            ),
            ("gh pr merge 7", "not a command yardd lets"),
            (
                "gh pr ready 8 -R example/widgets",
                "not the ticket's pull request",
            ),
            ("gh pr ready -R example/widgets", "named once"),
            // No `--repo`: gh would take the repository of the role's own
            // directory or `GH_REPO`, which yardd cannot see.
            (
                "gh pr ready 7",
                "records only with `--repo example/widgets`",
            ),
            (
                "gh pr comment 7 --body x",
                "records only with `--repo example/widgets`",
            ),
            (
                "gh pr create --head yard/t-1 --title T",
                "records only with `--repo example/widgets`",
            ),
            (
                "gh pr comment 7 --repo other/repo --body x",
                "not the ticket's repo",
            ),
            (
                "gh pr create -R example/widgets --title T",
                "--head <the ticket's branch>",
            ),
            ("cargo test", "not a command yardd lets"),
            // An option yardd does not list can add a ref or a remote.
            (
                "git push --follow-tags origin HEAD:yard/t-1",
                "`git push --follow-tags` is refused",
            ),
            (
                "git push --recurse-submodules=on-demand origin HEAD:yard/t-1",
                "is refused",
            ),
            ("git push -o x origin HEAD:yard/t-1", "is refused"),
            ("git push --atomic origin HEAD:yard/t-1", "is refused"),
            ("git push -- origin HEAD:yard/t-1", "is refused"),
            // gh reads a value joined to a short flag, and a cluster.
            (
                "gh pr create -R example/widgets --head yard/t-1 -Hyard/t-2",
                "yardd reads only the options",
            ),
            (
                "gh pr comment 7 -R example/widgets --body x -dRother/repo",
                "yardd reads only the options",
            ),
            (
                "gh pr comment 7 -R example/widgets -H=yard/t-2",
                "yardd reads only the options",
            ),
            (
                "gh pr ready 7 -R example/widgets --undo=false",
                "yardd reads only the options",
            ),
            // The shell would build arguments yardd cannot see.
            (
                "git push origin HEAD:yard/t-1 --push-option=$CI",
                "holds `$` outside single quotes",
            ),
            (
                "gh pr comment 7 -R example/widgets --body $ARGS",
                "holds `$` outside single quotes",
            ),
            (
                "gh pr comment 7 -R example/widgets --body \"$ARGS\"",
                "holds `$` outside single quotes",
            ),
            ("git push origin HEAD:yard/t-*", "holds `*`"),
            ("git push origin ~/x:yard/t-1", "holds `~`"),
            ("git push origin HEAD:yard/t-{1,2}", "holds `{`"),
            (
                "gh pr comment 7 #-R other/repo -R example/widgets",
                "holds `#`",
            ),
        ];
        for (command, why) in refused {
            let reason = ran_allowed(command, &scope(&clean)).unwrap_err();
            assert!(reason.contains(why), "{command}: {reason}");
        }
        let reason = ran_allowed(PUSH, &scope(&workflow)).unwrap_err();
        assert!(reason.contains(".github/workflows/ci.yml"), "{reason}");
        let reason = ran_allowed(PUSH, &scope(&unread)).unwrap_err();
        assert!(reason.contains("could not read the commits"), "{reason}");
    }
}
