//! A ticket whose group runs its members at the same time is one entry
//! naming each that runs (console-api.md, "Running members").

use super::tickets::{LEASE, append, json_of, sha};
use super::*;
use crate::conductor::{Event, ParkReason, ParkReport, Step};
use crate::ports::git::Worktree;
use crate::ports::job_runner::JobKind;
use crate::store::ReviewKind;
use crate::types::{JobId, ReviewId};

/// What the ticket page, the ticket list, the running list and `yard status`
/// say of `id`, each holding it once.
fn shown(world: &World, id: TicketId) -> [String; 4] {
    let once = |rows: &Value| {
        let of: Vec<&Value> = rows
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["ticket"] == id.to_string() || row["id"] == id.to_string())
            .collect();
        assert_eq!(of.len(), 1, "{rows}");
        of[0].clone()
    };
    let word = |value: &Value| value.as_str().unwrap().to_string();
    let page = json_of(world, &format!("/api/tickets/{id}"));
    let listed = once(&json_of(world, "/api/tickets")["tickets"]);
    let running = once(&json_of(world, "/api/system")["running"]);
    let clock: Arc<dyn Clock> = world.clock.clone();
    let (_, text) = crate::service::server::status(&world.config, &clock, &world.shared).unwrap();
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("running: "))
        .unwrap();
    [
        word(&page["position"]),
        word(&listed["position"]),
        word(&running["step"]),
        line.to_string(),
    ]
}

#[test]
fn a_ticket_is_one_entry_naming_the_running_members() {
    let text = crate::config::testing::own_roles(&crate::config::testing::grouped("yard.db"));
    let world = world_from("group-members", Duration::from_secs(5), None, None, &text);
    let id = crate::store::testing::ticket(&world.store, "Grouped", &[]).id;
    world.store.claim(id, &holder("lane-host"), LEASE).unwrap();
    world.shared.lock().running.insert(id);
    append(
        &world,
        id,
        &[
            Event::Claimed {
                holder: holder("lane-host"),
                worktree: Worktree {
                    path: "wt".into(),
                    branch: "lane".to_string(),
                },
            },
            Event::QuestionsAsked {
                job: JobId(1),
                questions: Vec::new(),
                description: Default::default(),
                warning: None,
                node: None,
            },
            Event::Built {
                job: JobId(2),
                commit: sha("a"),
                node: None,
            },
        ],
    );
    let run = world.store.start_run(id, "lane-host").unwrap();
    let [behaviour, code, check] = [JobKind::Behaviour, JobKind::Review, JobKind::Check]
        .map(|kind| world.store.new_job(run, id, kind).unwrap());
    let start = |job: &crate::store::Job| {
        world.store.set_job_handle(job.id, &job.key).unwrap();
    };
    let says = |members: &str| {
        let line = format!("{id} ({members})");
        assert_eq!(shown(&world, id), [members, members, members, &line]);
    };
    // No job is started yet: no member is named.
    let line = id.to_string();
    let waiting = "waiting to start";
    assert_eq!(shown(&world, id), [waiting, waiting, waiting, &line]);
    // The check still waits for its slot while the reviews run.
    start(&behaviour);
    start(&code);
    says("code review, behaviour review");
    start(&check);
    says("check, code review, behaviour review");

    // The first to end drops out, and the others stay in `members` order.
    let state = crate::ports::job_runner::JobState::Succeeded;
    world.store.finish_job(code.id, state, "log", None).unwrap();
    append(
        &world,
        id,
        &[Event::Reviewed {
            node: None,
            job: JobId(3),
            review: ReviewId(1),
            commit: sha("a"),
            findings: Vec::new(),
            kind: ReviewKind::Code,
            causes: Vec::new(),
        }],
    );
    says("check, behaviour review");

    // The check parks first: the review still running is still named.
    let failed = crate::ports::job_runner::JobState::Failed;
    world
        .store
        .finish_job(check.id, failed, "log", None)
        .unwrap();
    append(
        &world,
        id,
        &[Event::MemberParked {
            member: "check".to_string(),
            head: sha("a"),
            park: ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: "the check job failed".to_string(),
                logs: Vec::new(),
            },
        }],
    );
    says("behaviour review");
}
