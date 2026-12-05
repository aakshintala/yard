//! The deployer (`docs/design/worker.md`, section 9): sends the newest
//! tools deploy to each connected worker that keeps versions and is behind,
//! raises each `tools_failed` as an alert, and posts the deploy's note once
//! every host answered or after [`NOTE_AFTER`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::ports::job_runner::remote::Workers;
use crate::store::{NewPost, PostKind, Store, StoreError, ToolsWanted, YARDD};
use crate::worker::protocol::Message;

/// How long a deploy waits for hosts before its note names those that did
/// not answer.
pub const NOTE_AFTER: Duration = Duration::from_secs(5 * 60);

/// How often the deployer looks.
pub const TICK: Duration = Duration::from_secs(2);

/// The note lists this many old-version jobs, then counts the rest.
const LISTED: usize = 30;

pub struct Deployer {
    pub config: Config,
    pub workers: Arc<Workers>,
    round: Option<Round>,
}

/// The newest deploy, as this `yardd` has seen it go out.
struct Round {
    n: i64,
    since: Instant,
    /// Each host's answer: the version it installed, or why it failed.
    answered: BTreeMap<String, Result<String, String>>,
    /// The version each host held when the deploy was sent to it.
    before: BTreeMap<String, String>,
}

impl Deployer {
    pub fn new(config: Config, workers: Arc<Workers>) -> Deployer {
        Deployer {
            config,
            workers,
            round: None,
        }
    }

    /// Run until `yardd` is killed.
    pub fn run(mut self) {
        loop {
            let pass =
                Store::open_configured(&self.config, Arc::new(crate::ports::clock::SystemClock))
                    .and_then(|store| self.pass(&store, Instant::now()));
            if let Err(error) = pass {
                eprintln!("yardd: deploying tools: {error}");
            }
            std::thread::sleep(TICK);
        }
    }

    /// One look: send, read answers, and post the note when it is due.
    pub fn pass(&mut self, store: &Store, now: Instant) -> Result<(), StoreError> {
        let Some(tools) = &self.config.tools else {
            return Ok(());
        };
        let Some(newest) = store.newest_tools()? else {
            return Ok(());
        };
        if self.round.as_ref().is_none_or(|round| round.n != newest.n) {
            self.round = Some(Round {
                n: newest.n,
                since: now,
                answered: BTreeMap::new(),
                before: BTreeMap::new(),
            });
        }
        let Some(round) = self.round.as_mut() else {
            return Ok(());
        };
        let notify = self.config.tools_notify();
        let mut unpinned = BTreeSet::new();
        for connection in self.workers.connections() {
            let host = connection.host.clone();
            for answer in connection.take_answers() {
                match answer {
                    Message::ToolsOk { n, version } if n as i64 == round.n => {
                        round.answered.insert(host.clone(), Ok(version));
                    }
                    Message::ToolsFailed { n, sha, reason } => {
                        let body = format!(
                            "Tools deploy {n} ({sha}) failed on {host}: {reason}. \
                             Its jobs keep the version they started with."
                        );
                        for role in &notify {
                            post(store, PostKind::Alert, role, None, &body)?;
                        }
                        if n as i64 == round.n {
                            round.answered.insert(host.clone(), Err(reason));
                        }
                    }
                    _ => {}
                }
            }
            let held = connection.tools();
            if !held.pinned {
                unpinned.insert(host);
                continue;
            }
            match &held.at {
                Some(at) if at.n as i64 >= round.n => {
                    round
                        .answered
                        .entry(host)
                        .or_insert_with(|| Ok(at.version.clone()));
                }
                _ if held.sent == Some(newest.n as u64) => {}
                at => {
                    if let Some(at) = at {
                        round.before.insert(host.clone(), at.version.clone());
                    }
                    if let Err(error) = connection.send_tools(
                        &newest.repo,
                        &newest.sha,
                        newest.n as u64,
                        &tools.forbid,
                    ) {
                        eprintln!(
                            "yardd: sending tools deploy {} to {host}: {error}",
                            newest.n
                        );
                    }
                }
            }
        }
        if store.tools_noted(newest.n)? {
            return Ok(());
        }
        let waiting: Vec<String> = self
            .config
            .hosts
            .keys()
            .filter(|host| self.config.remote(host))
            .filter(|host| !unpinned.contains(*host) && !round.answered.contains_key(*host))
            .cloned()
            .collect();
        if !waiting.is_empty() && now.duration_since(round.since) < NOTE_AFTER {
            return Ok(());
        }
        let body = note(store, &newest, round, &waiting)?;
        store.atomically(|| {
            for role in &notify {
                post(store, PostKind::Note, role, newest.ticket, &body)?;
            }
            store.note_tools(newest.n, &waiting)
        })
    }
}

fn post(
    store: &Store,
    kind: PostKind,
    to: &str,
    ticket: Option<crate::types::TicketId>,
    body: &str,
) -> Result<(), StoreError> {
    store.new_post(&NewPost {
        sender: YARDD.to_string(),
        addressee: Some(to.to_string()),
        kind,
        ticket,
        reply_to: None,
        body: body.to_string(),
    })?;
    Ok(())
}

/// The text of a PR body's `## For running work` section, if it has one.
pub fn for_running_work(body: &str) -> Option<String> {
    let mut lines = body
        .lines()
        .skip_while(|line| line.trim() != "## For running work");
    lines.next()?;
    let text: Vec<&str> = lines.take_while(|line| !line.starts_with("## ")).collect();
    let text = text.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The deploy's note: what it is, what running work should do, whether
/// `delegate` changed, who did not answer, and which jobs run older tools.
fn note(
    store: &Store,
    wanted: &ToolsWanted,
    round: &Round,
    waiting: &[String],
) -> Result<String, StoreError> {
    let short = &wanted.sha[..wanted.sha.len().min(12)];
    let (title, running) = match wanted.ticket {
        Some(ticket) => {
            let ticket = store.ticket(ticket)?;
            (ticket.title, for_running_work(&ticket.body))
        }
        None => (format!("deployed by {}", wanted.by), None),
    };
    let pr = wanted.pr.map(|pr| format!(" (#{pr})")).unwrap_or_default();
    let mut lines = vec![format!("Tools deploy {} at {short}: {title}{pr}", wanted.n)];
    lines.push(match running {
        Some(text) => format!("For running work:\n{text}"),
        None => "For running work: no `## For running work` section.".to_string(),
    });
    let suffix = |version: &str| version.rsplit('-').next().unwrap_or("").to_string();
    let new: BTreeSet<String> = round
        .answered
        .values()
        .filter_map(|answer| answer.as_ref().ok())
        .map(|version| suffix(version))
        .collect();
    let old: BTreeSet<String> = round
        .before
        .values()
        .map(|version| suffix(version))
        .collect();
    lines.push(match (new.is_empty(), old.is_empty()) {
        (true, _) => "delegate: no host installed it.".to_string(),
        (_, true) => "delegate: no earlier version to compare.".to_string(),
        _ if new == old => "delegate: unchanged.".to_string(),
        _ => "delegate: changed.".to_string(),
    });
    lines.push(match waiting {
        [] => "Every host answered.".to_string(),
        hosts => format!(
            "Not answered after {} min: {}",
            NOTE_AFTER.as_secs() / 60,
            hosts.join(", ")
        ),
    });
    let older: Vec<_> = store
        .unfinished_pinned_jobs()?
        .into_iter()
        .filter(|job| !job.version.starts_with(short))
        .collect();
    if older.is_empty() {
        lines.push("No running job is on an older version.".to_string());
    } else {
        lines.push(format!("Jobs on an older version ({}):", older.len()));
        for job in older.iter().take(LISTED) {
            lines.push(format!(
                "- job {} on ticket {} ({}): {}",
                job.job.0, job.ticket.0, job.host, job.version
            ));
        }
        if older.len() > LISTED {
            lines.push(format!("... and {} more", older.len() - LISTED));
        }
    }
    let unpinned = store.unpinned_harnesses()?;
    if !unpinned.is_empty() {
        lines.push(format!(
            "Skills not pinned for running jobs of: {}",
            unpinned.join(", ")
        ));
    }
    Ok(lines.join("\n"))
}

/// `yard tools deploy <sha>`: ask for a deploy of a commit on the tools
/// repo's base branch.
pub fn deploy(
    store: &Store,
    config: &Config,
    lanes: &dyn super::Lanes,
    sha: &str,
    by: &str,
) -> Result<crate::cli::Output, crate::cli::CliError> {
    use crate::cli::CliError;
    let Some(tools) = &config.tools else {
        return Err(CliError::Service(
            "yard.toml has no [tools], so nothing deploys".to_string(),
        ));
    };
    if !lanes.commit_on_base(&tools.repo, sha)? {
        return Err(CliError::Service(format!(
            "{sha} is not on {}'s base branch: deploy a merged commit",
            tools.repo
        )));
    }
    let n = store.want_tools(&tools.repo, sha, None, None, by)?;
    Ok(output(
        serde_json::json!({"n": n, "repo": tools.repo, "sha": sha}),
        format!(
            "tools deploy {n}: {} at {sha}; workers install it now",
            tools.repo
        ),
    ))
}

/// `yard job retool`: move a running job to another tools version on its
/// host, append `tools.changed`, and report to flywheel when another name
/// moved it.
pub fn retool(
    store: &Store,
    config: &Config,
    workers: &Workers,
    job: crate::types::JobId,
    to: Option<&str>,
    why: &str,
    by: &str,
) -> Result<crate::cli::Output, crate::cli::CliError> {
    use crate::cli::CliError;
    let (job, ticket, host) = store
        .job_placed(job)?
        .ok_or_else(|| CliError::Service(format!("no job {}", job.0)))?;
    if job.state.is_some() {
        return Err(CliError::Service(format!("job {} has ended", job.id.0)));
    }
    let Some((_, unpinned)) = store.job_tools(job.id)? else {
        return Err(CliError::Service(format!(
            "job {} runs no tools version, so it cannot move",
            job.id.0
        )));
    };
    let connection = workers
        .get(&host)
        .ok_or_else(|| CliError::Service(format!("{host}'s worker is not connected")))?;
    let reply = connection
        .call(|id| Message::Retool {
            id,
            key: job.key.clone(),
            to: to.map(str::to_string),
        })
        .map_err(|error| CliError::Service(format!("retool job {}: {error}", job.id.0)))?;
    let Message::Reply { ok, .. } = reply else {
        return Err(CliError::Service(format!(
            "unexpected reply to retool: {reply:?}"
        )));
    };
    let (Some(from), Some(to)) = (ok["from"].as_str(), ok["to"].as_str()) else {
        return Err(CliError::Service(format!(
            "unexpected reply to retool: {ok}"
        )));
    };
    let payload = serde_json::json!({
        "job": job.id.0, "from": from, "to": to, "by": by, "why": why,
    });
    store.atomically(|| {
        store.append_event(ticket, "tools.changed", &payload)?;
        store.set_job_tools(job.id, to, &unpinned)?;
        if by != FLYWHEEL && config.role_names().contains(&FLYWHEEL) {
            store.new_post(&NewPost {
                sender: by.to_string(),
                addressee: Some(FLYWHEEL.to_string()),
                kind: PostKind::Report,
                ticket: Some(ticket),
                reply_to: None,
                body: format!(
                    "{by} moved job {} from tools {from} to {to}: {why}",
                    job.id.0
                ),
            })?;
        }
        Ok::<_, StoreError>(())
    })?;
    Ok(output(
        payload.clone(),
        format!("job {} moved from tools {from} to {to}", job.id.0),
    ))
}

const FLYWHEEL: &str = "flywheel";

/// `yard job show`: a job's record and the tools version it runs with.
pub fn show(
    store: &Store,
    job: crate::types::JobId,
) -> Result<crate::cli::Output, crate::cli::CliError> {
    use crate::cli::CliError;
    let (job, ticket, host) = store
        .job_placed(job)?
        .ok_or_else(|| CliError::Service(format!("no job {}", job.0)))?;
    let tools = store.job_tools(job.id)?;
    let state = match job.state {
        Some(state) => format!("{state:?}").to_lowercase(),
        None => "running".to_string(),
    };
    let mut text = format!(
        "job {} ({:?}) of {ticket} on {host}: {state}\ntools: {}",
        job.id.0,
        job.kind,
        tools
            .as_ref()
            .map_or("unpinned", |(version, _)| version.as_str()),
    );
    if let Some((_, unpinned)) = &tools
        && !unpinned.is_empty()
    {
        text.push_str(&format!("\nskills not pinned for: {}", unpinned.join(", ")));
    }
    Ok(output(
        serde_json::json!({
            "job": job.id.0,
            "ticket": ticket.0,
            "host": host,
            "kind": job.kind,
            "state": job.state,
            "tools": tools.as_ref().map(|(version, _)| version),
            "unpinned_skills": tools.map(|(_, unpinned)| unpinned).unwrap_or_default(),
        }),
        text,
    ))
}

fn output(value: serde_json::Value, text: String) -> crate::cli::Output {
    crate::cli::Output {
        value,
        text,
        code: 0,
        raw: false,
        notes: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::{TcpListener, TcpStream};

    use super::*;
    use crate::ports::job_runner::remote::Connection;
    use crate::store::{NewTicket, testing};
    use crate::types::Timestamp;
    use crate::worker::protocol::ToolsAt;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    /// The example config with `[tools]` set and every host's jobs in a
    /// worker.
    fn config() -> Config {
        let text = crate::config::testing::text("yard.db");
        let mut config = Config::parse(&text, std::path::Path::new("")).unwrap();
        config.tools = Some(crate::config::Tools {
            repo: "example/widgets".to_string(),
            notify: Some(vec!["switchyard".to_string()]),
            forbid: vec!["secret".to_string()],
        });
        for host in config.hosts.values_mut() {
            host.worker_token = Some("token".into());
        }
        config
    }

    /// A connection for `host` as yardd holds it, and the worker's end.
    fn connect(workers: &Workers, host: &str) -> (Arc<Connection>, BufReader<TcpStream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let worker = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (yardd, _) = listener.accept().unwrap();
        let connection = Arc::new(Connection::new(host, yardd));
        assert!(workers.insert(connection.clone()));
        (connection, BufReader::new(worker))
    }

    fn read(worker: &mut BufReader<TcpStream>) -> Message {
        let mut line = String::new();
        worker.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    /// A store whose tools repo merged `SHA` through a ticket whose body says
    /// what running work should do.
    fn merged() -> Store {
        let store = testing::store()
            .0
            .with_tools_repo(Some("example/widgets".to_string()));
        let ticket = store
            .new_ticket(&NewTicket {
                body: "## Problem\nx\n\n## For running work\nRestart your lane.\n\n## Done when\ny"
                    .to_string(),
                ..testing::new_ticket("tools: faster delegate", &[])
            })
            .unwrap();
        store
            .append_event(
                ticket.id,
                "merge.done",
                &serde_json::json!({"pr": 7, "commit": SHA}),
            )
            .unwrap();
        store
    }

    fn host(config: &Config) -> String {
        config.hosts.keys().next().unwrap().clone()
    }

    #[test]
    fn a_restarted_yardd_sends_the_merged_version_and_a_behind_worker_gets_it() {
        let (config, store) = (config(), merged());
        let workers = Arc::new(Workers::default());
        let (connection, mut worker) = connect(&workers, &host(&config));
        // The worker registered holding deploy 0's version: behind.
        connection.set_tools(
            true,
            Some(ToolsAt {
                version: "aaaaaaaaaaaa-11111111".to_string(),
                n: 0,
            }),
        );
        // A fresh deployer is what a yardd killed after `merge.done` starts.
        let mut deployer = Deployer::new(config.clone(), workers.clone());
        deployer.pass(&store, Instant::now()).unwrap();
        match read(&mut worker) {
            Message::Tools {
                sha,
                n,
                repo,
                forbid,
            } => {
                assert_eq!(
                    (sha.as_str(), n, repo.as_str()),
                    (SHA, 1, "example/widgets")
                );
                assert_eq!(forbid, vec!["secret".to_string()]);
            }
            other => panic!("{other:?}"),
        }
        // Sent once: a second pass waits for the answer.
        deployer.pass(&store, Instant::now()).unwrap();
        assert_eq!(connection.tools().sent, Some(1));
        // An unpinned worker is sent nothing.
        let workers = Arc::new(Workers::default());
        let (connection, _worker) = connect(&workers, &host(&config));
        connection.set_tools(false, None);
        Deployer::new(config, workers)
            .pass(&store, Instant::now())
            .unwrap();
        assert_eq!(connection.tools().sent, None);
    }

    #[test]
    fn the_note_names_the_pr_its_running_work_text_old_jobs_and_a_silent_host() {
        let (config, store) = (config(), merged());
        let ticket = store.new_ticket(&testing::new_ticket("lane", &[])).unwrap();
        let run = store.start_run(ticket.id, "lane-host").unwrap();
        let job = store
            .new_job(run, ticket.id, crate::ports::job_runner::JobKind::Build)
            .unwrap();
        store
            .set_job_tools(job.id, "aaaaaaaaaaaa-11111111", &[])
            .unwrap();
        let workers = Arc::new(Workers::default());
        let (connection, mut worker) = connect(&workers, &host(&config));
        connection.set_tools(true, None);
        let mut deployer = Deployer::new(config.clone(), workers);
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        assert!(matches!(read(&mut worker), Message::Tools { .. }));
        let since = Timestamp(0);
        // Not every host answered and five minutes have not passed: no note.
        if config.hosts.len() > 1 {
            deployer.pass(&store, start).unwrap();
            assert!(store.posts_since(since).unwrap().is_empty());
        }
        connection.receive(Message::ToolsOk {
            n: 1,
            version: format!("{}-22222222", &SHA[..12]),
        });
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let posts = store.posts_since(since).unwrap();
        assert_eq!(posts.len(), 1, "{posts:?}");
        let note = &posts[0];
        assert_eq!(
            (note.kind, note.addressee.as_str()),
            (PostKind::Note, "switchyard")
        );
        let body = &note.body;
        assert!(body.contains("tools: faster delegate (#7)"), "{body}");
        assert!(body.contains("Restart your lane."), "{body}");
        assert!(
            body.contains(&format!("job {} on ticket {}", job.id.0, ticket.id.0)),
            "{body}"
        );
        assert!(body.contains("aaaaaaaaaaaa-11111111"), "{body}");
        let silent: Vec<_> = config.hosts.keys().skip(1).cloned().collect();
        match silent.is_empty() {
            true => assert!(body.contains("Every host answered."), "{body}"),
            false => assert!(body.contains(&silent.join(", ")), "{body}"),
        }
        assert!(store.tools_noted(1).unwrap());
        // Posted once.
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        assert_eq!(store.posts_since(since).unwrap().len(), 1);
    }

    #[test]
    fn a_host_that_does_not_answer_is_named_after_five_minutes() {
        let (config, store) = (config(), merged());
        let workers = Arc::new(Workers::default());
        let mut deployer = Deployer::new(config.clone(), workers);
        let start = Instant::now();
        deployer.pass(&store, start).unwrap();
        assert!(store.posts_since(Timestamp(0)).unwrap().is_empty());
        deployer.pass(&store, start + NOTE_AFTER).unwrap();
        let body = &store.posts_since(Timestamp(0)).unwrap()[0].body;
        assert!(
            body.contains(&format!("Not answered after 5 min: {}", host(&config))),
            "{body}"
        );
        assert!(
            body.contains("No running job is on an older version."),
            "{body}"
        );
    }

    #[test]
    fn tools_failed_is_an_alert() {
        let (config, store) = (config(), merged());
        let workers = Arc::new(Workers::default());
        let (connection, _worker) = connect(&workers, &host(&config));
        connection.set_tools(true, None);
        connection.receive(Message::ToolsFailed {
            n: 1,
            sha: SHA.to_string(),
            reason: "bin/x holds a forbidden string".to_string(),
        });
        Deployer::new(config, workers)
            .pass(&store, Instant::now())
            .unwrap();
        let posts = store.posts_since(Timestamp(0)).unwrap();
        let alert = posts
            .iter()
            .find(|post| post.kind == PostKind::Alert)
            .unwrap();
        assert!(alert.body.contains("forbidden string"), "{}", alert.body);
    }

    #[test]
    fn a_deploy_off_the_base_branch_is_refused() {
        struct Base(bool);
        impl super::super::Lanes for Base {
            fn pass(
                &self,
                _: crate::types::TicketId,
                _: &super::super::Shared,
            ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
                unreachable!()
            }
            fn main_ci(
                &self,
                _: &str,
            ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError>
            {
                unreachable!()
            }
            fn adopt(
                &self,
                _: crate::types::TicketId,
                _: &str,
                _: &str,
            ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
                unreachable!()
            }
            fn commit_on_base(
                &self,
                _: &str,
                _: &str,
            ) -> Result<bool, crate::conductor::ConductorError> {
                Ok(self.0)
            }
        }
        let (config, store) = (config(), testing::store().0);
        let refused = deploy(&store, &config, &Base(false), SHA, "surveyor").unwrap_err();
        assert!(
            refused
                .to_string()
                .contains("not on example/widgets's base branch"),
            "{refused}"
        );
        assert_eq!(store.newest_tools().unwrap(), None);
        deploy(&store, &config, &Base(true), SHA, "surveyor").unwrap();
        let wanted = store.newest_tools().unwrap().unwrap();
        assert_eq!((wanted.sha.as_str(), wanted.by.as_str()), (SHA, "surveyor"));
    }

    #[test]
    fn the_running_work_section_is_read_up_to_the_next_heading() {
        let body = "## A\nx\n## For running work\nStop.\nThen start.\n## B\ny";
        assert_eq!(
            for_running_work(body).as_deref(),
            Some("Stop.\nThen start.")
        );
        assert_eq!(for_running_work("## A\nx"), None);
    }
}
