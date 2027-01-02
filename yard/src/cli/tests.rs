use std::cell::Cell;
use std::path::Path;

use super::*;
use crate::config::testing;
use crate::ports::PortError;
use crate::ports::clock::fake::FakeClock;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::github::live::stub::{Reply, Stub, reply};
use crate::ports::github::live::tests::key_file;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::ports::job_runner::{JobHandle, JobOutput, JobResult, JobSpec, JobState, Pick};
use crate::store::Cause;
use crate::store::testing::TicketEvents;
use crate::testing::TempDir;
use crate::types::Timestamp;
use parks::red_main_fix;

mod adopted_output;
mod asks;
mod basics;
mod board;
mod cards;
mod charter;
mod commands;
mod commitment_waits;
mod count_commitments;
mod decisions;
mod entry;
mod environment_evidence;
mod export;
mod external;
mod finding_cause;
mod model_move;
mod outside;
mod parks;
mod plan;
mod plan_review;
mod post_pages;
mod recipients;
mod red_main_verify;
mod report;
mod ruling_reason;
mod search_output;
mod shelf;
mod spec_gap_ruling;
mod split_answer;
mod state;
mod status_note;
mod subscriptions;
mod tickets;
mod work_edit;

/// A quote of a line that still shows each of `open`, as a Verifier
/// that keeps them open gives (D-203-1).
fn quoted(open: &[FindingId]) -> Vec<(FindingId, crate::ports::job_runner::Quote)> {
    open.iter()
        .map(|id| {
            let quote = crate::ports::job_runner::Quote {
                file: "src/lib.rs".to_string(),
                line: format!("still broken {}", id.0),
                why: "the fix's test does not reach it".to_string(),
            };
            (*id, quote)
        })
        .collect()
}

/// A temp directory with a config file and its database, the fakes, and
/// a clock the test controls.
struct World {
    dir: TempDir,
    config: Config,
    store: Store,
    code_host: FakeCodeHost,
    jobs: FakeJobRunner,
    git: FakeGit,
    clock: Arc<FakeClock>,
}

impl World {
    fn new(name: &str) -> World {
        World::on(name, &testing::full("yard.db"))
    }

    /// A world whose config file is `text`.
    fn on(name: &str, text: &str) -> World {
        let dir = temp_dir(name);
        let path = dir.join("yard.toml");
        std::fs::write(&path, text).unwrap();
        let config = Config::load(&path).unwrap();
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        World {
            store: Store::open(&config.database, clock.clone())
                .unwrap()
                .with_routing(config.park_routing()),
            clock,
            config,
            dir,
            code_host: FakeCodeHost::new(),
            jobs: FakeJobRunner::new(),
            git: FakeGit::new(),
        }
    }

    fn yard(&self, args: &[&str]) -> Result<Output, CliError> {
        self.yard_with_stdin(args, "")
    }

    /// `args` run as `caller`, whom yardd would name from the token.
    fn yard_as(&self, caller: &str, args: &[&str]) -> Result<Output, CliError> {
        let store = Store::open(&self.config.database, self.clock.clone())
            .unwrap()
            .with_routing(self.config.park_routing())
            .with_caller(caller);
        let env = Env {
            store: &store,
            config: &self.config,
            code_host: &self.code_host,
            jobs: &self.jobs,
            git: &self.git,
        };
        let args = ["yard", "--config", "unused.toml"].iter().chain(args);
        let cli = Cli::try_parse_from(args).unwrap();
        execute(&cli.command, &env, &mut "".as_bytes())
    }

    fn yard_command(&self, command: &Command, stdin: &str) -> Result<Output, CliError> {
        let env = Env {
            store: &self.store,
            config: &self.config,
            code_host: &self.code_host,
            jobs: &self.jobs,
            git: &self.git,
        };
        execute(command, &env, &mut stdin.as_bytes())
    }

    /// `args` run from activation `id` of `role`, as yardd serves a
    /// call made with its token.
    fn yard_in(&self, id: i64, role: &str, args: &[&str]) -> Result<Output, CliError> {
        let store = Store::open(&self.config.database, self.clock.clone())
            .unwrap()
            .with_routing(self.config.park_routing())
            .with_caller(role)
            .with_activation(id, role);
        let env = Env {
            store: &store,
            config: &self.config,
            code_host: &self.code_host,
            jobs: &self.jobs,
            git: &self.git,
        };
        let args = ["yard", "--config", "unused.toml"].iter().chain(args);
        let cli = Cli::try_parse_from(args).unwrap();
        execute(&cli.command, &env, &mut "".as_bytes())
    }

    /// Give `flywheel` activations: a charter, a model and a budget.
    fn activate_flywheel(&mut self) {
        let charter = self.dir.join("charter.md");
        let text = format!(
            "# Flywheel\n\nLand tickets.\n{}",
            crate::config::testing::MAY_DECIDE
        );
        std::fs::write(&charter, text).unwrap();
        let path = self.dir.join("yard.toml");
        let text = std::fs::read_to_string(&path).unwrap()
            + &crate::config::testing::authority(&self.dir)
            + &format!(
                "\n[roles.flywheel]\ncharter = {:?}\nmax_tokens_per_day = 1000000\n\
                     model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
                charter.display().to_string()
            );
        std::fs::write(&path, crate::config::testing::own_roles(&text)).unwrap();
        self.config = Config::load(&path).unwrap();
    }

    /// A running activation of `flywheel` on a note of its own, whose
    /// `seen_at` is now; the clock then moves on a second. Needs
    /// [`World::activate_flywheel`].
    fn activation(&self) -> i64 {
        let id = self.activation_now();
        self.clock.advance(std::time::Duration::from_secs(1));
        id
    }

    /// [`World::activation`] with the clock left where it is, so what
    /// follows shares its millisecond.
    fn activation_now(&self) -> i64 {
        let note = self.value(&[
            "post", "--from", "owner", "--to", "flywheel", "--kind", "post", "--text", "look",
        ]);
        let subject = crate::store::Subject::parse(&format!("post:{}", note["id"])).unwrap();
        let store = Store::open(&self.config.database, self.clock.clone())
            .unwrap()
            .with_routing(self.config.park_routing());
        let id = store
            .start_activation("flywheel", subject, "owner")
            .unwrap()
            .id;
        let started = crate::store::Started {
            key: format!("A-{id}"),
            ..crate::store::Started::default()
        };
        store.mark_running(id, &started).unwrap();
        id
    }

    fn yard_with_stdin(&self, args: &[&str], stdin: &str) -> Result<Output, CliError> {
        let env = Env {
            store: &self.store,
            config: &self.config,
            code_host: &self.code_host,
            jobs: &self.jobs,
            git: &self.git,
        };
        let args = ["yard", "--config", "unused.toml"].iter().chain(args);
        let cli = Cli::try_parse_from(args).unwrap();
        execute(&cli.command, &env, &mut stdin.as_bytes())
    }

    fn value(&self, args: &[&str]) -> Value {
        self.yard(args).unwrap().value
    }

    fn new_ticket(&self, title: &str, more: &[&str]) -> Value {
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--summary",
            "S",
            "--title",
            title,
            "--as-is",
        ];
        self.value(&[&new[..], more].concat())
    }
}

/// A dir of the test's own, removed when the guard drops, pass or fail.
fn temp_dir(name: &str) -> TempDir {
    let dir = TempDir::new("cli", name);
    // A check run under `dir` must not start the machine's sccache.
    crate::ports::job_runner::live::no_rustc_wrapper(&dir);
    dir
}

/// Review `bodies` on `ticket` under a claim, as a first review would,
/// and return the findings' ids.
fn reviewed(world: &World, ticket: TicketId, bodies: &[String]) -> Vec<FindingId> {
    use crate::store::{Held, ReviewKind};
    use crate::types::CommitSha;

    let store = &world.store;
    let held = Held {
        ticket,
        holder: "lane-a",
        lease: Duration::from_secs(60),
    };
    store.claim(ticket, "lane-a", held.lease).unwrap();
    let run = store.start_run(ticket, "lane-host").unwrap();
    let job = store.new_job(run, ticket, JobKind::Review).unwrap().id;
    let commit = CommitSha("c1".to_string());
    let bodies: Vec<(String, Cause)> = bodies
        .iter()
        .map(|body| (body.clone(), Cause::Implementation))
        .collect();
    let (_, findings) = store
        .record_review(
            held,
            ReviewKind::Code,
            &commit,
            job,
            &bodies,
            |review, ids| {
                Event::Reviewed {
                    node: None,
                    job,
                    review,
                    commit: commit.clone(),
                    findings: ids.to_vec(),
                    kind: ReviewKind::Code,
                    causes: vec![Cause::Implementation; ids.len()],
                }
                .to_row()
            },
        )
        .unwrap();
    findings
}

/// Run passes until the ticket stops at something other than GitHub
/// catching up with a push: each pushed commit's checks go green.
fn drive(world: &World) -> Output {
    drive_ticket(world, TicketId(1))
}

/// [`drive`] for `ticket`.
fn drive_ticket(world: &World, ticket: TicketId) -> Output {
    use crate::ports::github::CheckState;
    use crate::types::{CommitSha, PrNumber};

    let name = ticket.to_string();
    for _ in 0..20 {
        let args = ["run", &name, "--host", "lane-host", "--holder", "lane-a"];
        let output = world.yard(&args).unwrap();
        if output.code != EXIT_WAIT || output.value["step"] != "wait_ci" {
            return output;
        }
        let events = world.store.events(ticket).unwrap();
        let pushed = events.iter().rev().find(|e| e.name == "push.done").unwrap();
        let commit = CommitSha(pushed.payload["commit"].as_str().unwrap().to_string());
        let opened = events.iter().rev().find(|e| e.name == "open_pr.done");
        let pr = opened.map_or(1, |e| e.payload["pr"].as_i64().unwrap());
        let green = FakeCodeHost::snapshot(&commit, CheckState::Passed);
        world.code_host.set_pr(PrNumber(pr), green).unwrap();
    }
    panic!("the ticket did not stop in twenty passes");
}

/// A ticket whose review found `bodies`, driven to the `round_limit`
/// park. Each verify closes every open finding and adds `bodies` again,
/// so no finding is left open twice; the last verify's open ids are
/// returned.
fn parked_on_round_limit(name: &str, bodies: &[&str]) -> (World, Vec<i64>) {
    let world = World::new(name);
    world.new_ticket("Work", &[]);
    let findings: Vec<String> = bodies.iter().map(|body| body.to_string()).collect();
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: findings
            .iter()
            .map(|body| (body.clone(), Cause::Implementation))
            .collect(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    for _ in 0..5 {
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: findings.clone(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, verify);
    }
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK);
    assert_eq!(park.value["report"]["reason"], "round_limit");
    let count = bodies.len() as i64;
    (world, (5 * count + 1..=6 * count).collect())
}

/// A ticket whose verify held its one finding for surveyor, driven to the
/// `surveyor` park.
fn parked_on_surveyor(name: &str) -> World {
    let world = World::new(name);
    world.new_ticket("Work", &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("doc line a user sees".to_string(), Cause::Implementation)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    let verify = JobOutput::Verify {
        quotes: quoted(&[FindingId(1)]),
        reading: None,
        open: vec![FindingId(1)],
        blocks_main: Vec::new(),
        new: Vec::new(),
        surveyor: vec![FindingId(1)],
        preexisting: Vec::new(),
        causes: Vec::new(),
        elsewhere: Vec::new(),
        titles: Default::default(),
        failed: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Verify, JobState::Succeeded, verify);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "surveyor");
    world
}

fn fix_briefs(world: &World) -> Vec<String> {
    let started = world.jobs.started().into_iter();
    started
        .filter(|spec| spec.kind == JobKind::Fix)
        .map(|spec| spec.brief)
        .collect()
}

fn not_found(why: &str) -> JobOutput {
    JobOutput::Diagnosis(crate::ports::job_runner::Diagnosis::NotFound {
        ruled_out: vec![why.to_string()],
    })
}

/// A world whose bug ticket t-1 parked `no_ci_job` at `diagnose`: its
/// diagnosis confirmed a cause that fails only where the local check
/// does not run, and named no CI job that runs there.
fn parked_on_no_ci_job(name: &str) -> World {
    let world = World::new(name);
    world.new_ticket("Drops an item on macOS", &["--kind", "bug"]);
    let confirmed = crate::ports::job_runner::Diagnosis::Confirmed {
        file: "src/widget.rs".to_string(),
        line: 42,
        test: Some("widget::drops_on_macos".to_string()),
        command: None,
        local: false,
        ci_job: None,
        host: None,
        written: false,
        test_patch: None,
    };
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        JobOutput::Diagnosis(confirmed),
    );
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "no_ci_job");
    assert_eq!(park.value["report"]["step"], "diagnose");
    world
}

/// `yard ticket capture` on t-1 with `body`, by surveyor.
fn capture(world: &World, body: &str) -> Result<Output, CliError> {
    let args = [
        "ticket",
        "capture",
        "t-1",
        "--title",
        "Log the widget state",
        "--summary",
        "Logs the widget's state so the next drop can be diagnosed",
        "--body-file",
        "-",
        "--by",
        "surveyor",
    ];
    world.yard_with_stdin(&args, body)
}

/// A diagnose step whose `normal` and `deep` lists are `normal` and
/// `deep`: each entry a model and its effort. Providers are the default
/// `model:<model>`.
fn diagnose_step(
    world: &World,
    normal: &[(&str, Option<&str>)],
    deep: &[(&str, Option<&str>)],
) -> crate::config::Step {
    let entries = |list: &[(&str, Option<&str>)]| -> Vec<crate::config::Model> {
        list.iter()
            .map(|(model, effort)| {
                let mut entry = world.config.models.diagnose.get(Tier::Normal)[0].clone();
                entry.model = model.to_string();
                entry.provider = None;
                entry.effort = effort.map(str::to_string);
                entry
            })
            .collect()
    };
    let normal = entries(normal);
    crate::config::Step(crate::config::Tiers {
        small: normal.clone(),
        normal,
        deep: entries(deep),
    })
}

/// A diagnose model list with `normal` and `deep` set apart by `deep`'s one
/// model.
fn diagnose_lists(world: &World, normal: &str, deep: &str) -> crate::config::Step {
    diagnose_step(world, &[(normal, None)], &[(deep, None)])
}

/// Run the first diagnosis of a new bug on the `normal` list `first`, as
/// configured now, to a `cause_not_found` park. The runner picks from the
/// same list, so the job records it.
fn first_diagnosis_on(world: &mut World, first: &[(&str, Option<&str>)]) {
    let list = diagnose_step(world, first, first)
        .get(Tier::Normal)
        .to_vec();
    let list = list
        .iter()
        .map(|entry| crate::ports::job_runner::live::Model {
            harness: None,
            model: entry.model.clone(),
            effort: entry.effort.clone(),
            family: "family-a".to_string(),
            provider: entry.provider(),
            quota_key: entry.quota_key.clone(),
            equal: false,
        })
        .collect();
    world.jobs.use_list(JobKind::Diagnose, Tier::Normal, list);
    world.new_ticket("Drops an item", &["--kind", "bug"]);
    world.jobs.script(
        JobKind::Diagnose,
        JobState::Succeeded,
        not_found("the parser"),
    );
    assert_eq!(drive(world).value["report"]["reason"], "cause_not_found");
}

/// `yard diagnose again` on t-1: refused with the no-deep-list text and
/// no record written, or its output.
fn diagnose_again(world: &World) -> Result<Output, String> {
    let before = world.store.events(TicketId(1)).unwrap().len();
    let refused = world.yard(&["diagnose", "again", "t-1", "--by", "surveyor"]);
    if let Err(error) = &refused {
        let error = error.to_string();
        assert!(
            error.contains("no deep diagnose list is configured"),
            "{error}"
        );
        assert_eq!(world.store.events(TicketId(1)).unwrap().len(), before);
    }
    refused.map_err(|error| error.to_string())
}

/// A ticket whose `kind` job failed, parked `job_failed`.
fn parked_on_failed(name: &str, kind: JobKind) -> World {
    let world = World::new(name);
    world.new_ticket("Work", &[]);
    world.jobs.script(kind, JobState::Failed, JobOutput::None);
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "job_failed");
    world
}

/// A ticket whose PR is open, parked on its failed fix: the review before
/// the first push has passed, and red CI sent the fix.
fn parked_after_the_pr_opens(name: &str) -> World {
    use crate::ports::github::CheckState;

    let mut world = World::new(name);
    // Red CI starts a fix_ci job, whose brief the world's own directory lacks.
    world.config.jobs.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    world.new_ticket("Work", &[]);
    world.code_host.open_with(CheckState::Failed);
    let args = ["run", "t-1", "--host", "lane-host", "--holder", "lane-a"];
    // GitHub refuses the rerun, and the fix for the red CI fails: the
    // ticket parks.
    world
        .code_host
        .answer_next_rerun(crate::ports::github::Rerun::Refused("no".to_string()));
    world
        .jobs
        .script(JobKind::Fix, JobState::Failed, JobOutput::None);
    let park = world.yard(&args).unwrap();
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    assert_eq!(park.value["report"]["reason"], "job_failed");
    world
}

/// t-1525: a build whose context filled up leaves an empty text and the
/// error in `stderr`. It is tried once more, and a second such failure parks
/// saying that the context filled up.
#[test]
fn t1525_a_build_that_filled_its_context_is_retried_and_named() {
    let world = World::new("t1525-context-filled");
    world.new_ticket("Work", &[]);
    let error = "Autocompact is thrashing: the context refilled to the limit within 3 turns \
                 of the previous compact, 3 times in a row.";
    for _ in 0..2 {
        world
            .jobs
            .script_text(JobKind::Build, JobState::Failed, JobOutput::None, "");
        world.jobs.script_errors(JobKind::Build, error);
    }
    let park = drive(&world);
    assert_eq!(park.code, EXIT_PARK, "{}", park.text);
    let builds = world.jobs.started();
    let builds = builds.iter().filter(|spec| spec.kind == JobKind::Build);
    let seen = park.value["report"]["seen"].as_str().unwrap();
    assert_eq!(
        (builds.count(), seen.contains("context")),
        (2, true),
        "{}",
        park.text
    );
}

const NOTE: &str = "Keep that commit and go on.";

/// `world` with a repo's own `pr.md` that puts back `{decisions}`: the
/// shipped one holds none (descriptions.md, amendment 2), and the
/// placeholder stays valid for a repo that wants it.
fn listing_decisions(mut world: World) -> World {
    let own = "{link}\n\n{changed}\n\n## Decisions\n\n{decisions}\n\n{note}\n";
    world.config.templates.pr = crate::templates::PrTemplate::parse(own).unwrap();
    world
}

/// A job runner that runs `during` once, as its first job starts: a
/// stand-in for something happening while a conductor waits on a job.
struct During<'a> {
    jobs: &'a FakeJobRunner,
    during: std::cell::RefCell<Option<Box<dyn FnOnce() + 'a>>>,
}

impl JobRunner for During<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.jobs.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        let handle = self.jobs.start(key, spec)?;
        if let Some(during) = self.during.borrow_mut().take() {
            during();
        }
        Ok(handle)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.jobs.wait(job)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.jobs.result(job)
    }
}

/// Run `t-1` on `lane-host` with `jobs`.
fn pass(world: &World, jobs: &dyn JobRunner) -> Result<Output, CliError> {
    let env = Env {
        store: &world.store,
        config: &world.config,
        code_host: &world.code_host,
        jobs,
        git: &world.git,
    };
    let run = Command::Run(RunArgs {
        ticket: TicketId(1),
        host: Some("lane-host".to_string()),
        holder: None,
    });
    execute(&run, &env, &mut "".as_bytes())
}

/// A stand-in `claude` harness: a question pass gets no questions; any
/// other job writes a file into the worktree it runs in, and is done.
const FAKE_CLAUDE: &str = r#"#!/bin/sh
prompt=$(head -n 1)
case "$prompt" in
*yard-questions*) text='```yard-questions\n{\"questions\": [], \"estimate\": 100}\n```\nSTATUS: DONE' ;;
*) echo built > widget.txt; text='Built.\n\nSTATUS: DONE' ;;
esac
printf '%s\n' "{\"type\":\"result\",\"is_error\":false,\"session_id\":\"s-$$\",\"result\":\"$text\"}"
"#;

fn git(dir: &Path, args: &[&str]) {
    let status = crate::testing::command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// GitHub for one ticket whose PR does not exist yet: it opens PR #1 and
/// fails every other call.
fn open_pr_router(line: &str) -> Reply {
    let installation = r#"{"id": 42, "app_id": 1, "app_slug": "agents", "permissions": {"contents": "write"}, "account": {"login": "example"}}"#;
    let token = r#"{"token": "tok-1", "expires_at": "2026-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#;
    let pull = r#"{"number": 1, "state": "open", "merged_at": null,
            "head": {"sha": "c1", "ref": "yard/t-1"}, "base": {"ref": "main"}}"#;
    match line {
        "GET /repos/example/widgets/installation" => reply("", 200, installation),
        "POST /app/installations/42/access_tokens" => reply("", 201, token),
        "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1" => {
            reply("", 200, "[]")
        }
        "POST /repos/example/widgets/pulls" => reply("", 201, pull),
        // The build brief reads main's CI for its known failing tests.
        "GET /repos/example/widgets/commits/main/check-runs?per_page=100&page=1" => reply(
            "",
            200,
            r#"{"total_count": 1, "check_runs": [{"id": 1, "name": "ci",
                "status": "completed", "conclusion": "success",
                "app": {"slug": "other-ci"}}]}"#,
        ),
        "GET /repos/example/widgets/commits/main/status?per_page=100&page=1" => {
            reply("", 200, r#"{"state": "success", "statuses": []}"#)
        }
        // Main's head, and its push runs: none unfinished (t-717).
        "GET /repos/example/widgets/commits/main/status?per_page=1" => reply(
            "",
            200,
            r#"{"sha": "m1", "state": "success", "statuses": []}"#,
        ),
        "GET /repos/example/widgets/actions/runs?branch=main&event=push&head_sha=m1&per_page=100&page=1" => {
            reply("", 200, r#"{"total_count": 0, "workflow_runs": []}"#)
        }
        // Main's checks and statuses at its head: green (t-717).
        "GET /repos/example/widgets/commits/m1/check-runs?per_page=100&page=1" => reply(
            "",
            200,
            r#"{"total_count": 1, "check_runs": [{"id": 1, "name": "ci",
                "status": "completed", "conclusion": "success",
                "app": {"slug": "other-ci"}}]}"#,
        ),
        "GET /repos/example/widgets/commits/m1/status?per_page=100&page=1" => {
            reply("", 200, r#"{"state": "success", "statuses": []}"#)
        }
        other => reply("", 404, &format!("unexpected `{other}`")),
    }
}

#[test]
fn run_wires_the_live_adapters_from_the_config() {
    let dir = temp_dir("live");
    // A bare remote with one commit on `main`, and yard's clone of it.
    git(
        &dir,
        &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
    );
    let clone = dir.join("clones/example/widgets");
    std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
    git(
        &dir,
        &["clone", "--quiet", "remote.git", clone.to_str().unwrap()],
    );
    for (key, value) in [
        ("user.name", "yard test"),
        ("user.email", "yard-test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(&clone, &["config", key, value]);
    }
    std::fs::write(clone.join("README"), "widgets\n").unwrap();
    git(&clone, &["add", "README"]);
    git(&clone, &["commit", "--quiet", "-m", "first"]);
    git(&clone, &["push", "--quiet", "origin", "main"]);

    let claude = dir.join("bin/claude");
    std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
    std::fs::write(&claude, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let stub = Stub::serve(open_pr_router);
    let key = key_file("cli-live");
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{:?}", key), 1)
        .replacen("\"keys/reviewer.pem\"", &format!("{:?}", key), 1)
        .replacen(
            "program = \"claude\"",
            &format!("program = {:?}", claude),
            1,
        )
        .replacen("\"briefs\"", &format!("{:?}", briefs), 1)
        .replacen("\"cargo test\"", "\"test -f widget.txt\"", 1)
        + LIVE_PIPELINE;
    let path = dir.join("yard.toml");
    std::fs::write(&path, text).unwrap();
    let cli = |args: &[&str]| {
        let base = ["yard", "--direct", "--config", path.to_str().unwrap()];
        Cli::try_parse_from(base.iter().chain(args)).unwrap()
    };
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--summary",
        "S",
        "--title",
        "Add the widget",
        "--as-is",
    ];
    run(&cli(&new)).unwrap();

    // The PR opens, then the stub fails the first read of it.
    let error = run_live(&cli(&["run", "t-1", "--host", "lane-host"]), &yard_binary()).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("GET /repos/example/widgets/pulls/1"),
        "{error}"
    );
    let events = run(&cli(&["events", "t-1"])).unwrap().value;
    let names: Vec<&str> = events
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "placed",
            "claim.done",
            "questions.start_head",
            "job.model_picked",
            "wip.saved",
            "questions.done",
            "build.baseline",
            "build.start_state",
            "job.model_picked",
            "wip.saved",
            "build.done",
            "job.started",
            "wip.saved",
            "check.done",
            "push.done",
            "open_pr.done"
        ]
    );
    assert_eq!(events[3]["payload"]["model"], "model-a");
    assert_eq!(events[3]["payload"]["provider"], "model:model-a");
    assert_eq!(events[8]["payload"]["model"], "model-a");
    assert_eq!(events[15]["payload"]["pr"], 1);
    let pushed = events[14]["payload"]["commit"].as_str().unwrap();
    let remote = crate::testing::command("git")
        .args([
            "-C",
            dir.join("remote.git").to_str().unwrap(),
            "rev-parse",
            "yard/t-1",
        ])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&remote.stdout).trim(), pushed);
    // The check job's save is on the remote at the wip ref.
    let saved = events[12]["payload"]["commit"].as_str().unwrap();
    let wip = crate::testing::command("git")
        .args(["-C", dir.join("remote.git").to_str().unwrap()])
        .args(["rev-parse", "refs/yard/wip/yard/t-1"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&wip.stdout).trim(), saved);
    assert!(
        stub.lines()
            .contains(&"POST /repos/example/widgets/pulls".to_string())
    );
    let _ = std::fs::remove_file(&key);
    let _ = std::fs::remove_dir_all(&dir);
}

use crate::testing::yard_binary;

/// The live-adapters run reaches the PR without yardd's review job, which a
/// direct run cannot read: the owner's `unreviewed` setting lets this
/// pipeline publish and wait on CI with no review node.
const LIVE_PIPELINE: &str = r#"
[pipeline.default]
unreviewed = true

[pipeline.default.questions]
type = "job"
brief = "questions"
session = "fresh"
done = "build"

[pipeline.default.build]
type = "job"
brief = "build"
done = "check"

[pipeline.default.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.default.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.default.publish]
type = "publish"
done = "wait_ci"

[pipeline.default.wait_ci]
type = "wait_ci"
pass = "merge"

[pipeline.default.merge]
type = "merge"
"#;

/// The inverse of [`escape`], for the test: what a reader of the line does.
fn unescape(line: &str) -> String {
    let mut body = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            body.push(c);
            continue;
        }
        body.push(match chars.next() {
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some(other) => other,
            None => '\\',
        });
    }
    body
}

fn board_post(sender: &str, addressee: &str, body: &str) -> NewPost {
    NewPost {
        sender: sender.to_string(),
        addressee: Some(addressee.to_string()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: body.to_string(),
    }
}

fn board_wait(
    store: &Store,
    clock: &FakeClock,
    sleep: &dyn Fn(Duration),
    timeout: Option<Duration>,
) -> Result<Vec<Post>, CliError> {
    let pace = Pace { clock, sleep };
    wait_for_posts(store, &pace, "owner", 0, timeout, &mut || false)
}

/// Every post in the store, by id.
fn post_ids(world: &World) -> Vec<i64> {
    let mut ids = world
        .store
        .read_posts(&PostFilter {
            addressee: "all",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap()
        .iter()
        .map(|post| post.id)
        .collect::<Vec<_>>();
    ids.sort_unstable();
    ids
}

/// An activation whose session was prompted, a thread it was never
/// shown (written after the prompt, to `flywheel`), and the owner's
/// reply in it. Returns the activation, the root and the reply.
fn unshown_thread(world: &mut World, file: Option<&Path>) -> (i64, String, String) {
    world.activate_flywheel();
    let id = world.activation();
    let activation = world.store.activation(id).unwrap();
    let shown = world.store.write_seq().unwrap();
    world
        .store
        .record_prompt(activation.session_id.unwrap(), shown, Some(0), 0, "h", "j")
        .unwrap();
    let root = world
        .yard(&[
            "post",
            "--from",
            "owner",
            "--to",
            "flywheel",
            "--kind",
            "post",
            "--text",
            "a new thread",
        ])
        .unwrap()
        .text;
    let mut args = vec![
        "post",
        "--from",
        "owner",
        "--kind",
        "post",
        "--reply-to",
        &root,
        "--text",
        "also",
    ];
    let file = file.map(|file| file.to_str().unwrap().to_string());
    if let Some(file) = &file {
        args.extend(["--file", file]);
    }
    let later = world.yard(&args).unwrap().text;
    (id, root, later)
}

/// What `wait_retrying` did against a `yardd` that answers as `answers`
/// says, one per ask (the last one repeats): the `--timeout` and the
/// transport limit of each ask, the pauses, the stderr lines, the clock
/// at each ask, and the result. An ask takes `took` of the clock.
struct Retried {
    asked: Vec<(Option<u64>, Option<Duration>, Duration)>,
    slept: Vec<Duration>,
    lines: Vec<String>,
    result: Result<Output, CliError>,
}

fn retried(
    timeout: Option<u64>,
    took: Duration,
    answers: &[fn() -> Result<Output, CliError>],
) -> Retried {
    use std::cell::RefCell;
    let clock = FakeClock::new(Timestamp(0));
    let slept = RefCell::new(Vec::new());
    let sleep = |pause: Duration| {
        slept.borrow_mut().push(pause);
        clock.advance(pause);
    };
    let pace = Pace {
        clock: &clock,
        sleep: &sleep,
    };
    let request = Request {
        command: Command::Wait(WaitArgs {
            for_name: "surveyor".to_string(),
            after: 7,
            timeout,
        }),
        stdin: String::new(),
        token: None,
    };
    let mut asked = Vec::new();
    let mut lines = Vec::new();
    let result = wait_retrying(
        &pace,
        &request,
        &mut |request, within| {
            let Command::Wait(WaitArgs { after, timeout, .. }) = &request.command else {
                panic!("not a wait");
            };
            assert_eq!(*after, 7, "a retry keeps --after");
            let at = clock.monotonic();
            asked.push((*timeout, within, at));
            clock.advance(took);
            answers[(asked.len() - 1).min(answers.len() - 1)]()
        },
        &mut |line| lines.push(line.to_string()),
    );
    Retried {
        asked,
        slept: slept.into_inner(),
        lines,
        result,
    }
}

fn down() -> Result<Output, CliError> {
    Err(CliError::Unreachable("no answer".to_string()))
}

fn up() -> Result<Output, CliError> {
    Output::new(Vec::<Post>::new(), String::new())
}

fn cut_off() -> Result<Output, CliError> {
    Err(CliError::TimedOut("no answer in time".to_string()))
}

/// The owner's reply to a keep-list question from `yardd` is posted as
/// the console's reply is, and the store gives it the role that reads
/// it (console-api.md Amendment 14, "A reply to yardd").
fn owner_replies_to_yardds_question(store: &Store, ticket: TicketId) -> (Post, Post) {
    let body = r#"{"topic": "yard", "keep_list": true, "title": "Build the app (t-1): a workflow's permissions change", "context": [], "options": [{"key": "A", "label": "Approve the push", "recommended": false, "for": [], "against": []}], "recommendation": "R"}"#;
    let question = store
        .new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Question,
            ticket: Some(ticket),
            reply_to: None,
            body: body.to_string(),
        })
        .unwrap();
    let reply = store
        .new_post_tagged(
            &NewPost {
                sender: "owner".to_string(),
                addressee: None,
                kind: PostKind::Post,
                ticket: None,
                reply_to: Some(question.id),
                body: "This doesn't tell me what the change is!".to_string(),
            },
            &[],
        )
        .unwrap();
    (question, reply)
}

/// A ticket parked on questions, which `yard answer` answers.
fn parked_on_questions(name: &str) -> World {
    use crate::conductor::{ParkReport, Step};
    use crate::types::JobId;

    let world = World::new(name);
    world.new_ticket("a", &[]);
    let asked = Event::QuestionsAsked {
        job: JobId(1),
        questions: vec!["Fade or cut?".to_string()],
        description: Default::default(),
        warning: None,
        node: None,
    };
    let park = Event::Parked(ParkReport {
        step: Step::Questions,
        reason: ParkReason::Questions,
        seen: "questions no doc answers".to_string(),
        logs: Vec::new(),
    });
    for event in [asked, park] {
        let (name, payload) = event.to_row().unwrap();
        world
            .store
            .append_event(TicketId(1), &name, &payload)
            .unwrap();
    }
    world
}

/// `role`'s decision post on t-1 from activation `id`.
fn decide_on_ticket(world: &World, id: i64, role: &str, text: &str) {
    // A decision from an activation opens with its `Read at` line (R19).
    let text = &format!("Read at: none.\n{text}");
    world
        .yard_in(
            id,
            role,
            &[
                "post",
                "--from",
                role,
                "--to",
                "owner",
                "--kind",
                "decision",
                "--ticket",
                "t-1",
                "--text",
                &format!("Rule on the ticket\n{text}"),
            ],
        )
        .unwrap();
    world.clock.advance(std::time::Duration::from_secs(1));
}

/// `role`'s `repo` decision in `repo`, from activation `id` when given.
fn decide_in_repo(
    world: &World,
    id: Option<i64>,
    role: &str,
    repo: &str,
    text: &str,
) -> Result<Output, CliError> {
    // A minor repo decision with no --to is to nobody; from an
    // activation it opens with its `Read at` line (R19).
    let text = &format!("Read at: none.\n{text}");
    let args = [
        "post",
        "--from",
        role,
        "--kind",
        "decision",
        "--reach",
        "repo",
        "--repo",
        repo,
        "--doc",
        "d.md",
        "--text",
        &format!("Rule for the repo\n{text}"),
    ];
    let output = match id {
        Some(id) => world.yard_in(id, role, &args),
        None => world.yard(&args),
    };
    world.clock.advance(std::time::Duration::from_secs(1));
    output
}
