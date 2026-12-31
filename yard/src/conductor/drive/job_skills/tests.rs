//! Which skills a job starts with: its node's, pinned.

use std::sync::Arc;
use std::time::Duration;

use super::super::*;
use crate::config::Config;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::store::testing::{store, ticket};

/// Keep `tables`, described as `description` at `version`, as the pack read.
fn keep(config: &Config, version: &str, description: &str) {
    let dir = config.jobs.state.join("skills/example/skills");
    std::fs::create_dir_all(&dir).unwrap();
    let state = json!({"index": {"version": version, "problems": [], "skills": [
        {"name": "tables", "description": description, "size": 1, "files": []},
    ]}, "read_at": null, "failing": null});
    std::fs::write(dir.join("pack.json"), state.to_string()).unwrap();
}

#[test]
fn a_resumed_job_keeps_its_version_and_a_missing_name_alerts_once() {
    let dir = crate::testing::TempDir::new("job-skills", "pin");
    let (store, _) = store();
    let lease = Duration::from_secs(600);
    let first = ticket(&store, "first", &[]);
    let mut config = crate::conductor::settings::testing::config_leased(&first.repo, lease);
    config.jobs.state = dir.to_path_buf();
    config.skills = Some(crate::config::Skills {
        repo: "example/skills".into(),
    });
    config.pipelines = crate::conductor::pipeline_load::load(
        "[pipeline.default.code_review]\nskills = { tables = \"useful\", absent = \"always\" }\n",
    )
    .unwrap();
    let config = Arc::new(config);
    let jobs = FakeJobRunner::new();
    let git = FakeGit::new();
    let code_host = FakeCodeHost::new();

    let head = CommitSha("a".repeat(40));
    let review = |ticket: &Ticket, resume: Option<String>| {
        store.claim(ticket.id, "lane", lease).unwrap();
        let run = store.start_run(ticket.id, "lane").unwrap();
        let conductor = Conductor {
            store: &store,
            code_host: &code_host,
            jobs: &jobs,
            git: &git,
            holder: "lane".into(),
            host: "lane".into(),
            passes: dir.join("passes"),
            repo: ticket.repo.clone(),
            config: config.clone(),
            fresh: None,
            hosts: None,
            others: None,
            retake: None,
            told_main_red: Default::default(),
        };
        let mut spec = JobSpec {
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Review,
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
        };
        spec.lane.resume = resume;
        // The fake job changes nothing, so the step after the start may halt.
        let _ = conductor.run_job(Step::Review, run, &spec, Some(&head), false);
        jobs.started().pop().expect("a review started").lane.skills
    };
    let useful = |description: &str| vec![("tables".to_string(), description.to_string())];

    keep(&config, "v1", "first reading");
    assert_eq!(review(&first, None).useful, useful("first reading"));
    let key: String = store.jobs(first.id).unwrap()[0].key.clone();

    keep(&config, "v2", "second reading");
    let second = ticket(&store, "second", &[]);
    let resumed = review(&second, Some(key));
    assert_eq!(resumed.useful, useful("first reading"));
    assert!(resumed.held);
    let third = ticket(&store, "third", &[]);
    assert_eq!(review(&third, None).useful, useful("second reading"));

    let alerts: Vec<String> = store
        .posts_after(0)
        .unwrap()
        .into_iter()
        .map(|post| post.body)
        .filter(|body| body.contains("pipeline.default.code_review.skills.absent"))
        .collect();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
}
