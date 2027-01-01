//! Server wiring from helper requests to worker orders.
use super::slot_host_tests;
use super::*;
use crate::StoreConfig;
use crate::conductor::ConductorError;
use crate::ports::{
    PortError,
    job_runner::{
        JobHandle, JobResult, JobRunner, JobSpec, JobState,
        live::{LiveJobRunner, Order, OutputLimits},
    },
};
use crate::store::Activating;
use crate::types::Timestamp;
use std::{path::PathBuf, sync::Mutex};

struct Capture {
    orders: Arc<Mutex<Vec<Order>>>,
    runner: LiveJobRunner,
}
impl JobRunner for Capture {
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.orders
            .lock()
            .unwrap()
            .push(self.runner.prepare_order(spec, &[])?);
        Ok(JobHandle(key.to_string()))
    }
    fn find(&self, _: &str) -> Result<Option<JobHandle>, PortError> {
        Ok(None)
    }
    fn stop(&self, _: &str) -> Result<(), PortError> {
        unreachable!()
    }
    fn wait(&self, _: &JobHandle) -> Result<JobState, PortError> {
        unreachable!()
    }
    fn result(&self, _: &JobHandle) -> Result<JobResult, PortError> {
        unreachable!()
    }
}
struct LanesCapture {
    orders: Arc<Mutex<Vec<Order>>>,
    dir: PathBuf,
}
impl Lanes for LanesCapture {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<crate::conductor::Report, ConductorError> {
        unreachable!()
    }
    fn main_ci(&self, _: &str) -> Result<crate::ports::github::BaseCi, ConductorError> {
        unreachable!()
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!()
    }
    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        Ok(Box::new(
            crate::ports::job_runner::fake::FakeJobRunner::new(),
        ))
    }
    fn base_head(&self, _: &str) -> Result<Option<crate::types::CommitSha>, PortError> {
        Ok(Some(crate::types::CommitSha("abc".into())))
    }
    fn slot_helper_place(
        &self,
        _: &str,
        _: &str,
        _: TicketId,
        _: &crate::types::CommitSha,
    ) -> Result<(PathBuf, Box<dyn JobRunner>), PortError> {
        let config = crate::worker::tests::worker_config(&self.dir, "127.0.0.1:1", "test");
        Ok((
            self.dir.clone(),
            Box::new(Capture {
                orders: self.orders.clone(),
                runner: LiveJobRunner::new(config.live()),
            }),
        ))
    }
}
#[test]
fn job_run_resolves_slot_output_limits_into_worker_orders() {
    let dir = crate::testing::TempDir::new("slot-host", "outputs");
    let text = crate::config::testing::full("yard.db").replacen(
        "[jobs]",
        "[jobs]\noutput_max_files = 7\noutput_max_mb = 3\noutput_total_mb = 11",
        1,
    );
    let mut config = crate::config::Config::parse(&text, dir.path()).unwrap();
    config.hosts = slot_host_tests::config(&dir, &["box"], 2).hosts;
    let repo = config.repos.keys().next().unwrap().clone();
    let (mut server, _peers) = slot_host_tests::server(config.clone(), &[("box", &[&repo], false)]);
    let orders = Arc::new(Mutex::new(Vec::new()));
    server.lanes = Arc::new(LanesCapture {
        orders: orders.clone(),
        dir: dir.path().to_path_buf(),
    });
    let store = Store::open_configured(&config, server.clock.clone()).unwrap();
    let mut routing = crate::store::testing::routing();
    routing.activating.insert(
        "flywheel".into(),
        Activating {
            wake_on: Vec::new(),
            max_parallel: 4,
            max_tokens_per_day: None,
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    let store = store.with_routing(routing);
    let activation = store.note_status("example/widgets", "owner").unwrap();
    crate::store::testing::execute(
        &store,
        "UPDATE activations SET state = 'running' WHERE id = ?1",
        [activation],
    );
    let token = "yard_role_test_output";
    store
        .issue_activation_token(
            activation,
            "flywheel",
            &actor::hash(token),
            Timestamp(i64::MAX),
        )
        .unwrap();
    let caller = Caller {
        actor: actor::Actor::Identity("role:flywheel".into()),
        token: Presented::Valid(Box::new(
            store.token_by_hash(&actor::hash(token)).unwrap().unwrap(),
        )),
    };
    let request = |output: bool, slot: bool| {
        let mut command = crate::cli::Cli::try_parse_from([
            "yard",
            "job",
            "run",
            "--model",
            "model-a",
            "--prompt-file",
            "-",
            "--slot",
        ])
        .unwrap()
        .command;
        if let Command::Job {
            command: JobCommand::Run {
                output: o, slot: s, ..
            },
        } = &mut command
        {
            *o = output;
            *s = slot;
        }
        Request {
            command,
            stdin: "Read.".into(),
            token: None,
        }
    };
    for output in [true, false] {
        let req = request(output, true);
        server
            .job_run("model-a", None, Some(None), None, &req, &caller)
            .unwrap();
    }
    let orders = orders.lock().unwrap();
    assert_eq!(
        orders[0].outputs,
        Some(OutputLimits {
            files: 7,
            mb: 3,
            total_mb: 11
        })
    );
    assert_eq!(orders[1].outputs, None);
    drop(orders);
    // `--keep` with `--slot` and `--output`: the id alone is the answer, and
    // the note says that the commitment is recorded.
    let mut kept = request(true, true);
    let Command::Job {
        command: JobCommand::Run { keep, .. },
    } = &mut kept.command
    else {
        unreachable!()
    };
    *keep = true;
    let out = server
        .job_run("model-a", None, Some(None), None, &kept, &caller)
        .unwrap();
    let job = crate::types::JobId(out.text.parse().unwrap());
    let commitment = store.kept_commitment(job).unwrap().unwrap();
    assert_eq!(out.notes.len(), 2);
    assert_eq!(out.notes[1], format!("job {} is placed on box", job.0));
    assert!(
        out.notes[0].contains(&format!("C-{} is recorded", commitment.id)),
        "{:?}",
        out.notes
    );
    // The chief's and the owner's jobs outlive the command already.
    for identity in ["role:chief", actor::OWNER_IDENTITY] {
        let mut unbound = store.token_by_hash(&actor::hash(token)).unwrap().unwrap();
        unbound.activation_id = None;
        let caller = Caller {
            actor: actor::Actor::Identity(identity.into()),
            token: Presented::Valid(Box::new(unbound)),
        };
        let err = server
            .job_run("model-a", None, None, None, &kept, &caller)
            .unwrap_err();
        assert!(err.to_string().contains("already outlives"), "{err}");
    }
    if let Command::Job {
        command: JobCommand::Run {
            slot, output, edit, ..
        },
    } = &mut kept.command
    {
        (*slot, *output, *edit) = (false, false, true);
    }
    let err = server
        .execute(&kept, &caller, None, &mut || false)
        .unwrap_err();
    assert!(err.to_string().contains("--keep conflicts with --edit"));
    let err = server
        .execute(&request(true, false), &caller, None, &mut || false)
        .unwrap_err();
    assert!(matches!(err, CliError::Usage(_)) && err.to_string().contains("--output needs --slot"));

    let helper = store.helpers(activation, false).unwrap().remove(0);
    let job_dir = config.jobs.state.join(&helper.key);
    std::fs::create_dir_all(job_dir.join("out/large")).unwrap();
    std::fs::write(job_dir.join("out/stdout"), [0, 255, 10]).unwrap();
    crate::ports::job_runner::live::outputs::finish_for_test(
        &job_dir,
        &OutputLimits {
            files: 7,
            mb: 3,
            total_mb: 11,
        },
    )
    .unwrap();
    std::fs::write(
        config.jobs.state.join(&helper.key).join("stdout"),
        b"job log",
    )
    .unwrap();
    let manifest = server.job_output(helper.id.0, None, &caller).unwrap();
    assert!(
        manifest.text.contains("stdout\t3") && manifest.text.contains("large\tnot a regular file")
    );
    let file = server
        .job_output(helper.id.0, Some("stdout"), &caller)
        .unwrap();
    assert_eq!(file.value["output_base64"], "AP8K");
    assert!(
        server
            .job_output(helper.id.0, Some("large"), &caller)
            .is_err()
    );
    assert!(
        server
            .job_output(helper.id.0, Some("unknown"), &caller)
            .is_err()
    );
    crate::store::testing::execute(
        &store,
        "UPDATE activations SET state = 'ended', end_reason = 'settled', ended_at = 1000 WHERE id = ?1",
        [activation],
    );
    let later = store.note_status("example/widgets", "owner").unwrap();
    store
        .issue_activation_token(
            later,
            "flywheel",
            &actor::hash("later"),
            Timestamp(i64::MAX),
        )
        .unwrap();
    let later_caller = Caller {
        actor: actor::Actor::Identity("role:flywheel".into()),
        token: Presented::Valid(Box::new(
            store.token_by_hash(&actor::hash("later")).unwrap().unwrap(),
        )),
    };
    assert!(server.job_output(helper.id.0, None, &later_caller).is_ok());
    assert_eq!(
        server
            .job_output(helper.id.0, Some("stdout"), &later_caller)
            .unwrap()
            .value["output_base64"],
        "AP8K"
    );
    store
        .issue_activation_token(later, "other", &actor::hash("other"), Timestamp(i64::MAX))
        .unwrap();
    let other = Caller {
        actor: actor::Actor::Identity("role:other".into()),
        token: Presented::Valid(Box::new(
            store.token_by_hash(&actor::hash("other")).unwrap().unwrap(),
        )),
    };
    assert!(server.job_output(helper.id.0, None, &other).is_err());
    assert!(
        server
            .job_output(helper.id.0, Some("stdout"), &other)
            .is_err()
    );

    // Remote-staged outputs remain readable when both layouts exist.
    let outputs = job_dir.join("outputs");
    std::fs::create_dir_all(outputs.join("files")).unwrap();
    std::fs::write(outputs.join("outputs.json"), br#"{"kept":[{"name":"stdout","size":3}],"skipped":[{"name":"large","reason":"over file size"}]}"#).unwrap();
    std::fs::write(outputs.join("files/stdout"), [0, 255, 10]).unwrap();
    assert!(
        server
            .job_output(helper.id.0, None, &caller)
            .unwrap()
            .text
            .contains("large\tover file size")
    );
    assert_eq!(
        server
            .job_output(helper.id.0, Some("stdout"), &caller)
            .unwrap()
            .value["output_base64"],
        "AP8K"
    );
    assert!(
        server
            .job_output(helper.id.0, Some("large"), &caller)
            .is_err()
    );
    assert!(
        server
            .job_output(helper.id.0, Some("unknown"), &caller)
            .is_err()
    );
    assert!(server.job_output(helper.id.0, None, &later_caller).is_ok());
    assert_eq!(
        server
            .job_output(helper.id.0, Some("stdout"), &later_caller)
            .unwrap()
            .value["output_base64"],
        "AP8K"
    );
    assert!(server.job_output(helper.id.0, None, &other).is_err());
    assert!(
        server
            .job_output(helper.id.0, Some("stdout"), &other)
            .is_err()
    );

    // With no manifest written yet, a helper still running says so and names the wait.
    let _ = std::fs::remove_dir_all(job_dir.join("outputs"));
    let _ = std::fs::remove_file(job_dir.join(crate::ports::job_runner::live::outputs::MANIFEST));
    let err = server
        .job_output(helper.id.0, None, &later_caller)
        .unwrap_err();
    assert!(
        err.to_string().contains("still running") && err.to_string().contains("yard job wait"),
        "{err}"
    );

    // Ended with no manifest, its outputs are not available: it does not
    // say they were never kept, and a file request is the missing-file error.
    store
        .finish_helper(
            helper.id,
            crate::values::runner::JobState::Succeeded,
            "",
            (None, &crate::values::runner::Usage::default()),
            None,
        )
        .unwrap();
    let ended = server.job_output(helper.id.0, None, &later_caller).unwrap();
    assert!(
        ended.text.contains("not available") && ended.text.contains("output_keep_days"),
        "{}",
        ended.text
    );
    let err = server
        .job_output(helper.id.0, Some("stdout"), &later_caller)
        .unwrap_err();
    assert!(err.to_string().contains("no kept output named"), "{err}");

    // The real collection path writes an empty manifest for a helper that
    // kept nothing: the listing says so, and a file request still names none.
    // A helper that wrote no files still has its empty `out` directory.
    let _ = std::fs::remove_dir_all(job_dir.join("out"));
    std::fs::create_dir_all(job_dir.join("out")).unwrap();
    let _ = std::fs::remove_file(job_dir.join("stdout"));
    crate::ports::job_runner::live::outputs::finish_for_test(
        &job_dir,
        &OutputLimits {
            files: 7,
            mb: 3,
            total_mb: 11,
        },
    )
    .unwrap();
    let kept_nothing = server.job_output(helper.id.0, None, &later_caller).unwrap();
    assert_eq!(
        kept_nothing.text,
        format!("helper job {} ended and kept no outputs", helper.id.0)
    );
    let err = server
        .job_output(helper.id.0, Some("stdout"), &later_caller)
        .unwrap_err();
    assert!(err.to_string().contains("no kept output named"), "{err}");
}

#[test]
fn job_output_of_a_job_that_is_not_a_helper_names_the_command_that_reads_it() {
    // t-3448: a check job is read by `job log`, a model job (a build or a
    // fix, say) by `session show` with its job key; an id no job has keeps
    // "no helper job".
    let dir = crate::testing::TempDir::new("slot-host", "not-a-helper");
    let mut config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    config.hosts = slot_host_tests::config(&dir, &["box"], 2).hosts;
    let repo = config.repos.keys().next().unwrap().clone();
    let (server, _peers) = slot_host_tests::server(config.clone(), &[("box", &[&repo], false)]);
    let store = Store::open_configured(&config, server.clock.clone()).unwrap();
    let ticket = crate::store::testing::ticket(&store, "one", &[]).id;
    let run = store.start_run(ticket, "box").unwrap();
    let caller = Caller {
        actor: actor::Actor::Admin,
        token: Presented::None,
    };
    let refusal = |job: i64| match server.job_output(job, None, &caller) {
        Err(CliError::Service(text)) => text,
        Err(CliError::Store(error)) => error.to_string(),
        other => panic!("job {job}: expected a refusal, got {:?}", other.map(|_| ())),
    };
    let build = store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    let check = store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Check)
        .unwrap();
    let fix = store
        .new_job(run, ticket, crate::ports::job_runner::JobKind::Fix)
        .unwrap();
    let (build_id, check_id, fix_id) = (build.id.0, check.id.0, fix.id.0);
    assert_eq!(
        refusal(build_id),
        format!(
            "job {build_id} is a build job: `yard session show {}` reads its session",
            build.key
        )
    );
    assert_eq!(
        refusal(check_id),
        format!("job {check_id} is a check job: `yard job log {check_id}` reads it")
    );
    assert_eq!(
        refusal(fix_id),
        format!(
            "job {fix_id} is a fix job: `yard session show {}` reads its session",
            fix.key
        )
    );
    assert!(refusal(999).contains("no helper job 999"));
}
