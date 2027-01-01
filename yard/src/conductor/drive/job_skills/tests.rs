//! Which skills a job starts with: its node's, pinned.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::super::*;
use crate::config::Config;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::job_runner::SkillText;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::ports::job_runner::live::tests::prompt_of;
use crate::skills::Pack;
use crate::store::testing::{store, ticket};
use crate::store::{Cause, ReviewKind};
use crate::types::Timestamp;
use crate::values::pipeline::SkillUse;
use crate::values::runner::MergeConflict;

const LEASE: Duration = Duration::from_secs(600);

/// Keep `tables`, described as `description` at `version`, as the pack read.
fn keep(config: &Config, version: &str, description: &str) {
    let dir = config.jobs.state.join("skills/example/skills");
    std::fs::create_dir_all(&dir).unwrap();
    let state = json!({"index": {"version": version, "problems": [], "skills": [
        {"name": "tables", "description": description, "size": 1, "files": []},
    ]}, "read_at": null, "failing": null});
    std::fs::write(dir.join("pack.json"), state.to_string()).unwrap();
}

struct World<'a> {
    store: &'a Store,
    config: &'a Arc<Config>,
    dir: &'a crate::testing::TempDir,
    jobs: &'a FakeJobRunner,
    git: &'a FakeGit,
    code_host: &'a FakeCodeHost,
}

impl World<'_> {
    fn spec(&self, ticket: &Ticket, kind: JobKind) -> JobSpec {
        JobSpec {
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind,
            edit: false,
            worktree: PathBuf::from("lane"),
            brief: String::new(),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: Tier::Normal,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            not_harness: Vec::new(),
            token: None,
            quota: Default::default(),
            models: None,
            head: None,
            slot: None,
            command: None,
            builds: None,
            lane: Default::default(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        }
    }

    fn conductor(&self, ticket: &Ticket) -> Conductor<'_> {
        Conductor {
            store: self.store,
            code_host: self.code_host,
            jobs: self.jobs,
            git: self.git,
            holder: "lane".into(),
            host: "lane".into(),
            passes: self.dir.join("passes"),
            repo: ticket.repo.clone(),
            config: self.config.clone(),
            fresh: None,
            hosts: None,
            others: None,
            retake: None,
            told_main_red: Default::default(),
        }
    }

    /// The job of `spec` as it started, at `step` of `ticket`.
    fn start(
        &self,
        ticket: &Ticket,
        step: Step,
        spec: JobSpec,
        head: Option<&CommitSha>,
    ) -> JobSpec {
        // A test that wrote the ticket's history holds the claim already.
        let _ = self.store.claim(ticket.id, "lane", LEASE);
        let run = self.store.start_run(ticket.id, "lane").unwrap();
        // The fake job changes nothing, so the step after the start may halt.
        let _ = self
            .conductor(ticket)
            .run_job(step, run, &spec, head, false);
        self.jobs.started().pop().expect("a job started")
    }
}

/// A config whose pipeline is `pipeline`, its state under `dir`.
fn configured(dir: &crate::testing::TempDir, repo: &str, pipeline: &str) -> Arc<Config> {
    let mut config = crate::conductor::settings::testing::config_leased(repo, LEASE);
    config.jobs.state = dir.to_path_buf();
    config.skills = Some(crate::config::Skills {
        repo: "example/skills".into(),
    });
    config.pipelines = crate::conductor::pipeline_load::load(pipeline).unwrap();
    Arc::new(config)
}

fn run_git(dir: &Path, args: &[&str]) {
    let output = crate::testing::command(crate::testing::git())
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Read a pack holding each of `skills`, a name and its description, from a
/// local repository.
fn publish(dir: &crate::testing::TempDir, config: &Config, skills: &[(&str, &str)]) {
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    run_git(&work, &["init", "-q", "-b", "trunk"]);
    run_git(dir, &["init", "-q", "--bare", "-b", "trunk", "pack.git"]);
    for (name, description) in skills {
        std::fs::create_dir_all(work.join(name)).unwrap();
        let text = format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n");
        std::fs::write(work.join(name).join("SKILL.md"), text).unwrap();
    }
    run_git(&work, &["add", "-A"]);
    run_git(&work, &["commit", "-q", "-m", "skills"]);
    run_git(&work, &["push", "-q", "../pack.git", "trunk"]);
    let pack = Pack::of(config).unwrap();
    let url = format!("file://{}", dir.join("pack.git").display());
    pack.refresh(|| Ok((pack.git(), url)), Timestamp(1))
        .unwrap();
}

/// The name and kind of each skill, as the job got them.
fn given(text: &SkillText) -> Vec<(&str, SkillUse)> {
    text.skills
        .iter()
        .map(|(name, how, _)| (name.as_str(), *how))
        .collect()
}

#[test]
fn a_job_started_during_a_pass_reads_the_current_selection() {
    let dir = crate::testing::TempDir::new("job-skills", "fresh-selection");
    let (store, _) = store();
    let ticket = ticket(&store, "review", &[]);
    let started = configured(&dir, &ticket.repo, "");
    let current = configured(
        &dir,
        &ticket.repo,
        "[pipeline.default.code_review]\nskills = { tables = \"useful\" }\n",
    );
    publish(&dir, &current, &[("tables", "Current instructions.")]);
    let jobs = FakeJobRunner::new();
    let (git, code_host) = (FakeGit::new(), FakeCodeHost::new());
    let world = World {
        store: &store,
        config: &started,
        dir: &dir,
        jobs: &jobs,
        git: &git,
        code_host: &code_host,
    };
    let fresh = || current.clone();
    let mut conductor = world.conductor(&ticket);
    conductor.fresh = Some(&fresh);
    store.claim(ticket.id, "lane", LEASE).unwrap();
    let run = store.start_run(ticket.id, "lane").unwrap();
    let head = CommitSha("a".repeat(40));
    let _ = conductor.run_job(
        Step::Review,
        run,
        &world.spec(&ticket, JobKind::Review),
        Some(&head),
        false,
    );
    let job = jobs.started().pop().unwrap();
    assert_eq!(given(&job.lane.skills), vec![("tables", SkillUse::Useful)]);
}

#[test]
fn a_build_and_a_merge_repair_get_their_own_nodes_skills() {
    let dir = crate::testing::TempDir::new("job-skills", "build");
    let (store, _) = store();
    let first = ticket(&store, "first", &[]);
    let config = configured(
        &dir,
        &first.repo,
        "[pipeline.default.build]\nskills = { tdd = \"always\", design = \"useful\" }\n\
         [pipeline.default.code_review]\nskills = { read = \"always\", design = \"useful\" }\n\
         [pipeline.default.fix]\nskills = { design = \"always\" }\n",
    );
    publish(
        &dir,
        &config,
        &[
            ("tdd", "Test first."),
            ("design", "Shape it."),
            ("read", "Read all."),
        ],
    );
    let jobs = FakeJobRunner::new();
    let (git, code_host) = (FakeGit::new(), FakeCodeHost::new());
    let world = World {
        store: &store,
        config: &config,
        dir: &dir,
        jobs: &jobs,
        git: &git,
        code_host: &code_host,
    };

    let head = CommitSha("a".repeat(40));
    let build = |ticket: &Ticket| {
        let baseline = Event::Other {
            name: "build.baseline".to_string(),
            payload: json!({"head": head}),
        };
        store.claim(ticket.id, "lane", LEASE).unwrap();
        world
            .conductor(ticket)
            .append(ticket.id, &baseline)
            .unwrap();
        world.start(
            ticket,
            Step::Build,
            world.spec(ticket, JobKind::Build),
            None,
        )
    };
    let review = |ticket: &Ticket| {
        let spec = world.spec(ticket, JobKind::Review);
        world.start(ticket, Step::Review, spec, Some(&head))
    };
    let second = ticket(&store, "second", &[]);
    let third = ticket(&store, "third", &[]);
    let fourth = ticket(&store, "fourth", &[]);
    // Each node's brief, for two tickets: its own skills, in name order and
    // ahead of the ticket, in the part the two briefs share.
    for (jobs, listed, full) in [
        (
            [build(&first), build(&second)],
            "- `yard skill show design`: Shape it.",
            "### Skill: tdd\n\n---\nname: tdd",
        ),
        (
            [review(&third), review(&fourth)],
            "- `yard skill show design`: Shape it.",
            "### Skill: read\n\n---\nname: read",
        ),
    ] {
        let [one, two] = jobs.map(|spec| prompt_of(&spec));
        let shared: String = one
            .chars()
            .zip(two.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a)
            .collect();
        // The two part only at their ticket numbers, past the skills.
        assert!(shared.ends_with("## Ticket t-"), "{shared}");
        assert!(shared.contains(listed), "{one}");
        assert!(shared.contains(full), "{one}");
        assert!(!shared.contains("yard skill show tdd"), "{one}");
        assert!(!shared.contains("yard skill show read"), "{one}");
    }

    let merging = ticket(&store, "merging", &[]);
    let mut spec = world.spec(&merging, JobKind::Fix);
    spec.conflict = Some(MergeConflict {
        main: head.clone(),
        files: vec!["a.rs".to_string()],
        generated: Vec::new(),
    });
    let repair = world
        .start(&merging, Step::Merge, spec, Some(&head))
        .lane
        .skills;
    assert_eq!(given(&repair), vec![("design", SkillUse::Always)]);
}

#[test]
fn a_verify_gets_the_skills_of_the_review_that_owns_the_finding() {
    let dir = crate::testing::TempDir::new("job-skills", "verify");
    let (store, _) = store();
    let first = ticket(&store, "first", &[]);
    let config = configured(
        &dir,
        &first.repo,
        "[pipeline.default.code_review]\nskills = { code = \"useful\" }\n\
         [pipeline.default.behaviour_review]\nskills = { \"run it's\" = \"useful\" }\n",
    );
    publish(
        &dir,
        &config,
        &[("code", "Read it."), ("run it's", "Run it.")],
    );
    let jobs = FakeJobRunner::new();
    let (git, code_host) = (FakeGit::new(), FakeCodeHost::new());
    let world = World {
        store: &store,
        config: &config,
        dir: &dir,
        jobs: &jobs,
        git: &git,
        code_host: &code_host,
    };

    let head = CommitSha("a".repeat(40));
    let holder = "lane".to_string();
    store.claim(first.id, &holder, LEASE).unwrap();
    let run = store.start_run(first.id, "lane").unwrap();
    let job = store.new_job(run, first.id, JobKind::Behaviour).unwrap().id;
    let held = crate::store::Held {
        ticket: first.id,
        holder: &holder,
        lease: LEASE,
    };
    let findings = [("one".to_string(), Cause::Implementation)];
    store
        .record_review(
            held,
            ReviewKind::Behaviour,
            &head,
            job,
            &findings,
            |review, ids| {
                Event::Reviewed {
                    job,
                    review,
                    commit: head.clone(),
                    findings: ids.to_vec(),
                    kind: ReviewKind::Behaviour,
                    node: Some("behaviour_review".to_string()),
                    causes: Vec::new(),
                }
                .to_row()
            },
        )
        .unwrap();

    let spec = world.spec(&first, JobKind::Verify);
    let verify = world.start(&first, Step::Verify, spec, Some(&head));
    assert_eq!(
        given(&verify.lane.skills),
        vec![("run it's", SkillUse::Useful)]
    );
    // The command in the brief takes the name as one argument.
    let prompt = prompt_of(&verify);
    assert!(
        prompt.contains(r"`yard skill show 'run it'\''s'`: Run it."),
        "{prompt}"
    );
}

#[test]
fn a_resume_keeps_an_empty_pin_and_the_repository_it_started_on() {
    let dir = crate::testing::TempDir::new("job-skills", "kept");
    let (store, _) = store();
    let first = ticket(&store, "first", &[]);
    let none = configured(&dir, &first.repo, "");
    let named = configured(
        &dir,
        &first.repo,
        "[pipeline.default.code_review]\nskills = { code = \"always\" }\n",
    );
    publish(&dir, &named, &[("code", "Read it.")]);
    let mut moved = (*named).clone();
    moved.skills = Some(crate::config::Skills {
        repo: "example/other".into(),
    });
    let moved = Arc::new(moved);
    let jobs = FakeJobRunner::new();
    let (git, code_host) = (FakeGit::new(), FakeCodeHost::new());
    let head = CommitSha("a".repeat(40));
    let review = |config: &Arc<Config>, ticket: &Ticket, resume: Option<String>| {
        let world = World {
            store: &store,
            config,
            dir: &dir,
            jobs: &jobs,
            git: &git,
            code_host: &code_host,
        };
        let mut spec = world.spec(ticket, JobKind::Review);
        spec.lane.resume = resume;
        world
            .start(ticket, Step::Review, spec, Some(&head))
            .lane
            .skills
    };
    let key = |ticket: &Ticket| store.jobs(ticket.id).unwrap()[0].key.clone();

    assert_eq!(review(&none, &first, None).skills, Vec::new());
    let second = ticket(&store, "second", &[]);
    let resumed = review(&named, &second, Some(key(&first)));
    assert_eq!(resumed.skills, Vec::new());

    let third = ticket(&store, "third", &[]);
    let started = review(&named, &third, None);
    assert_eq!(given(&started), vec![("code", SkillUse::Always)]);
    let fourth = ticket(&store, "fourth", &[]);
    let resumed = review(&moved, &fourth, Some(key(&third)));
    assert_eq!(resumed.skills, started.skills);
}

#[test]
fn a_resumed_job_keeps_its_version_and_a_missing_name_alerts_once() {
    let dir = crate::testing::TempDir::new("job-skills", "pin");
    let (store, _) = store();
    let first = ticket(&store, "first", &[]);
    let config = configured(
        &dir,
        &first.repo,
        "[pipeline.default.code_review]\nskills = { tables = \"useful\", absent = \"always\" }\n",
    );
    let jobs = FakeJobRunner::new();
    let git = FakeGit::new();
    let code_host = FakeCodeHost::new();

    let head = CommitSha("a".repeat(40));
    let review = |ticket: &Ticket, resume: Option<String>| {
        let world = World {
            store: &store,
            config: &config,
            dir: &dir,
            jobs: &jobs,
            git: &git,
            code_host: &code_host,
        };
        let mut spec = world.spec(ticket, JobKind::Review);
        spec.lane.resume = resume;
        world
            .start(ticket, Step::Review, spec, Some(&head))
            .lane
            .skills
    };
    let useful = |description: &str| {
        vec![(
            "tables".to_string(),
            SkillUse::Useful,
            description.to_string(),
        )]
    };

    keep(&config, "v1", "first reading");
    // An earlier alert for a longer name is not one for `absent`.
    let longer = configured(
        &dir,
        &first.repo,
        "[pipeline.default.code_review]\nskills = { absent-extra = \"useful\" }\n",
    );
    let world = World {
        store: &store,
        config: &longer,
        dir: &dir,
        jobs: &jobs,
        git: &git,
        code_host: &code_host,
    };
    let zeroth = ticket(&store, "zeroth", &[]);
    let spec = world.spec(&zeroth, JobKind::Review);
    world.start(&zeroth, Step::Review, spec, Some(&head));
    assert_eq!(review(&first, None).skills, useful("first reading"));
    let key: String = store.jobs(first.id).unwrap()[0].key.clone();

    keep(&config, "v2", "second reading");
    let second = ticket(&store, "second", &[]);
    let resumed = review(&second, Some(key));
    assert_eq!(resumed.skills, useful("first reading"));
    assert!(resumed.held);
    let third = ticket(&store, "third", &[]);
    assert_eq!(review(&third, None).skills, useful("second reading"));

    let alerts: Vec<String> = store
        .posts_after(0)
        .unwrap()
        .into_iter()
        .map(|post| post.body)
        .filter(|body| body.contains("`pipeline.default.code_review.skills.absent`"))
        .collect();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
}
