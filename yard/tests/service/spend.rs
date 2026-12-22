use super::*;

/// The brake stops a ticket past this many times the median: the default,
/// which the tests' configs keep (read from it, so a change to it does not
/// break these tests).
const SPEND_FACTOR: u32 = yard::config::Limits::DEFAULT.spend_factor;
pub(super) const FACTOR: f64 = SPEND_FACTOR as f64;

#[test]
fn the_spend_brake_stops_a_ticket_past_spend_factor_times_the_median() {
    let mut world = World::new("brake");
    let spent = |id: TicketId, tokens: u64, cost_usd: f64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job_using(
                job.id,
                JobState::Succeeded,
                "log",
                Some(tokens),
                &paid(cost_usd),
            )
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 100, 1.0);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, 100, FACTOR + 0.5);
    // Exactly `FACTOR` times the median is not past it: this one launches.
    let boundary = world.ticket("boundary", TicketKind::Task);
    spent(boundary, 100, FACTOR);

    assert_eq!(world.tick(), [boundary]);
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(
        stop.payload,
        json!({
            "measure": "cost", "tokens": 100, "median_tokens": 100, "cost_usd": FACTOR + 0.5,
            "median_cost_usd": 1.0, "median_of": "tier", "median_tier": "normal",
            "median_sample": 3, "estimated_share": 0.0, "estimated_jobs": 0,
            "jobs_at_zero": 0, "for": "flywheel", "factor": SPEND_FACTOR
        })
    );

    // Once unparked, the brake lets it run.
    world.ask(&["unpark", "t-4", "--by", "flywheel", "--why", "go on"]);
    assert_eq!(world.tick(), [costly]);
}

/// A stored `limits.spend_factor` of 2 is the brake's factor at admission:
/// a ticket at 2.5 times the median stops, though the default 8 lets it
/// run, and `spend.stopped` records the 2.
#[test]
fn a_set_spend_factor_is_the_brakes_factor_and_the_stop_records_it() {
    let mut world = World::new("brake-set-factor");
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent_on(
            &world.store,
            merged,
            JobKind::Build,
            Some(Tier::Normal),
            Some(1.0),
        );
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    let costly = world.ticket("costly", TicketKind::Task);
    spent_on(
        &world.store,
        costly,
        JobKind::Build,
        Some(Tier::Normal),
        Some(2.5),
    );
    world.ask(&["set", "limits.spend_factor", "2", "--why", "brake sooner"]);

    assert_eq!(world.tick(), Vec::<TicketId>::new());
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["factor"], 2);
    assert_ne!(2, SPEND_FACTOR, "the default would have let it run");
}

/// A started job of `kind` on `id` that cost `cost_usd`, picked under
/// `tier` when one is given.
fn spent_on(store: &Store, id: TicketId, kind: JobKind, tier: Option<Tier>, cost_usd: Option<f64>) {
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, kind).unwrap();
    if let Some(tier) = tier {
        let model = JobModel::of("example/large", "example");
        store.set_job_model(job.id, &model, tier).unwrap();
    }
    store.set_job_handle(job.id, "job").unwrap();
    let usage = cost_usd.map(paid).unwrap_or_default();
    store
        .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
        .unwrap();
    store.end_run(run, "done").unwrap();
}

/// Three merged tickets of one normal-tier build job at $1 each: a median
/// of $1.
fn merged_at_a_dollar(world: &World) {
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent_on(
            &world.store,
            merged,
            JobKind::Build,
            Some(Tier::Normal),
            Some(1.0),
        );
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
}

fn braked(world: &World, ticket: TicketId) -> Option<serde_json::Value> {
    let mut medians = yard::dispatcher::Medians::new();
    let stopped =
        yard::dispatcher::brake(&world.store, ticket, &mut medians, SPEND_FACTOR).unwrap();
    let events = world.store.events(ticket).unwrap();
    let stop = events
        .into_iter()
        .find(|event| event.name == "spend.stopped");
    assert_eq!(stopped, stop.is_some());
    stop.map(|stop| stop.payload)
}

/// A ticket set to `tier` with one build job that cost `cost_usd`.
fn ticket_at(world: &World, title: &str, tier: Tier, cost_usd: f64) -> TicketId {
    let id = world.ticket(title, TicketKind::Task);
    if tier != Tier::Normal {
        world.store.set_tier(id, tier, "surveyor").unwrap();
    }
    spent_on(&world.store, id, JobKind::Build, Some(tier), Some(cost_usd));
    id
}

fn merged(world: &World, id: TicketId) {
    let payload = json!({"pr": 1, "commit": "m"});
    world
        .store
        .append_event(id, "merge.done", &payload)
        .unwrap();
}

/// Six merged normal-tier tickets at $3.70, and one merged deep-tier ticket
/// for each cost in `deep`.
fn merged_normal_and_deep(world: &World, deep: &[f64]) {
    for n in 0..6 {
        let id = ticket_at(world, &format!("normal{n}"), Tier::Normal, 3.7);
        merged(world, id);
    }
    for (n, cost) in deep.iter().enumerate() {
        let id = ticket_at(world, &format!("deep{n}"), Tier::Deep, *cost);
        merged(world, id);
    }
}

/// D-547-1: a large-tier ticket costing what its peers cost is not stopped,
/// though it is past the brake's factor times the smaller tickets' median.
#[test]
fn the_spend_brake_compares_a_ticket_with_merged_tickets_of_its_tier() {
    let world = World::new("brake-tier-peers");
    merged_normal_and_deep(&world, &[11.5, 12.0, 12.5]);
    // Past `FACTOR` times the normal tier's (and all tickets') median of
    // $3.70, but not past `FACTOR` times the deep tier's median of $12.
    let cost = FACTOR * 3.7 + 0.5;
    let deep = ticket_at(&world, "deep", Tier::Deep, cost);
    assert_eq!(braked(&world, deep), None);
    // The same cost on a normal-tier ticket is past its peers' median.
    let normal = ticket_at(&world, "normal", Tier::Normal, cost);
    let stop = braked(&world, normal).unwrap();
    assert_eq!(stop["median_of"], "tier");
    assert_eq!(stop["median_tier"], "normal");
    assert_eq!(stop["median_sample"], 6);
    assert_eq!(stop["median_cost_usd"], 3.7);
}

#[test]
fn with_fewer_than_three_tickets_of_its_tier_the_brake_uses_all_tickets() {
    let world = World::new("brake-tier-few");
    merged_normal_and_deep(&world, &[12.0, 12.0]);
    // Past `FACTOR` times the all-tickets median of $3.70.
    let deep = ticket_at(&world, "deep", Tier::Deep, FACTOR * 3.7 + 0.5);
    let stop = braked(&world, deep).unwrap();
    assert_eq!(stop["median_of"], "all");
    assert_eq!(stop["median_tier"], serde_json::Value::Null);
    assert_eq!(stop["median_sample"], 8);
    assert_eq!(stop["median_cost_usd"], 3.7);
}

#[test]
fn a_ticket_past_spend_factor_times_its_tiers_median_still_stops() {
    let world = World::new("brake-tier-past");
    merged_normal_and_deep(&world, &[11.5, 12.0, 12.5]);
    let boundary = ticket_at(&world, "boundary", Tier::Deep, FACTOR * 12.0);
    assert_eq!(braked(&world, boundary), None);
    let deep = ticket_at(&world, "deep", Tier::Deep, FACTOR * 12.0 + 0.5);
    let stop = braked(&world, deep).unwrap();
    assert_eq!(stop["measure"], "cost");
    assert_eq!(stop["cost_usd"], FACTOR * 12.0 + 0.5);
    assert_eq!(stop["median_of"], "tier");
    assert_eq!(stop["median_tier"], "deep");
    assert_eq!(stop["median_sample"], 3);
    assert_eq!(stop["median_cost_usd"], 12.0);
}

/// The tier is the effective one: a conductor's raise counts, for the
/// ticket braked and for each merged ticket in the sample.
#[test]
fn the_brake_groups_by_the_effective_tier_a_raise_included() {
    let world = World::new("brake-tier-raised");
    let raise = json!({"to": "deep", "paths": ["src/deep.rs"]});
    for n in 0..6 {
        let id = ticket_at(&world, &format!("normal{n}"), Tier::Normal, 3.7);
        merged(&world, id);
    }
    for n in 0..3 {
        let id = ticket_at(&world, &format!("raised{n}"), Tier::Normal, 12.0);
        world.store.append_event(id, "tier.raised", &raise).unwrap();
        merged(&world, id);
    }
    let ticket = ticket_at(&world, "t", Tier::Normal, FACTOR * 3.7 + 0.5);
    world
        .store
        .append_event(ticket, "tier.raised", &raise)
        .unwrap();
    assert_eq!(braked(&world, ticket), None);
    assert_eq!(world.store.effective_tier(ticket).unwrap(), Tier::Deep);
}

/// A job with no cost counts at the median cost of the repo's jobs of its
/// step and the tier recorded on its row.
#[test]
fn a_job_with_no_cost_counts_at_the_median_of_its_step_and_tier() {
    let world = World::new("brake-tier");
    merged_at_a_dollar(&world);
    // A deep build on a ticket not merged cost more than `FACTOR` times the
    // $1 median.
    let deep_cost = FACTOR + 2.0;
    let deep = world.ticket("deep", TicketKind::Task);
    spent_on(
        &world.store,
        deep,
        JobKind::Build,
        Some(Tier::Deep),
        Some(deep_cost),
    );

    // One deep job with no cost counts at the deep median, `deep_cost`,
    // though the ticket's own tier is normal.
    let silent = world.ticket("silent", TicketKind::Task);
    spent_on(&world.store, silent, JobKind::Build, Some(Tier::Deep), None);
    let stop = braked(&world, silent).unwrap();
    assert_eq!(stop["cost_usd"], deep_cost);
    assert_eq!(stop["estimated_jobs"], 1);
    assert_eq!(stop["jobs_at_zero"], 0);
    // The runner estimated none of it.
    assert_eq!(stop["estimated_share"], 0.0);

    // A normal job with no cost counts at the normal median, $1.
    let normal = world.ticket("normal", TicketKind::Task);
    spent_on(
        &world.store,
        normal,
        JobKind::Build,
        Some(Tier::Normal),
        None,
    );
    assert_eq!(braked(&world, normal), None);
}

/// A job with no tier recorded falls back to its step's median across
/// tiers, and a step with no costed job counts as $0, which the payload
/// counts.
#[test]
fn a_job_with_no_cost_falls_back_to_its_step_then_to_zero() {
    let world = World::new("brake-estimate");
    merged_at_a_dollar(&world);
    let silent = world.ticket("silent", TicketKind::Task);
    for _ in 0..SPEND_FACTOR {
        spent_on(&world.store, silent, JobKind::Build, None, None);
    }
    // `FACTOR` jobs at the step's median of $1 is not past `FACTOR` times $1.
    assert_eq!(braked(&world, silent), None);
    spent_on(&world.store, silent, JobKind::Build, None, None);
    let stop = braked(&world, silent).unwrap();
    assert_eq!(stop["measure"], "cost");
    assert_eq!(stop["cost_usd"], FACTOR + 1.0);
    assert_eq!(stop["estimated_jobs"], SPEND_FACTOR + 1);

    // No diagnose job has a cost: those count as $0, and are counted.
    let blind = world.ticket("blind", TicketKind::Task);
    spent_on(
        &world.store,
        blind,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR + 0.5),
    );
    spent_on(
        &world.store,
        blind,
        JobKind::Diagnose,
        Some(Tier::Normal),
        None,
    );
    spent_on(&world.store, blind, JobKind::Diagnose, None, None);
    let stop = braked(&world, blind).unwrap();
    assert_eq!(stop["cost_usd"], FACTOR + 0.5);
    assert_eq!(stop["estimated_jobs"], 0);
    assert_eq!(stop["jobs_at_zero"], 2);

    // A job never started is not counted at the estimate.
    let unstarted = world.ticket("unstarted", TicketKind::Task);
    for _ in 0..=SPEND_FACTOR {
        let run = world.store.start_run(unstarted, "lane-host").unwrap();
        let job = world.store.new_job(run, unstarted, JobKind::Build).unwrap();
        world
            .store
            .finish_job(job.id, JobState::Failed, "not started", None)
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    }
    assert_eq!(braked(&world, unstarted), None);
}

/// A job with no cost is counted at a median, or as $0 when its step has
/// none, so `yard status` shows how many jobs of each step and runner
/// recorded no cost (t-456: those ended before `cost_source` apart),
/// and how many of them the brake counts as $0.
#[test]
fn status_shows_the_jobs_without_cost_per_step_and_runner() {
    let world = World::new("status-costless");
    let empty = world.ask(&["status"]);
    assert_eq!(empty.value["jobs_without_cost"], json!({}));
    assert_eq!(empty.value["jobs_at_zero"], json!({}));
    let ticket = world.ticket("silent", TicketKind::Task);
    spent_on(&world.store, ticket, JobKind::Build, None, None);
    spent_on(&world.store, ticket, JobKind::Build, None, None);
    spent_on(&world.store, ticket, JobKind::Build, None, Some(1.0));
    // No diagnose job has a cost: this one is counted as $0.
    spent_on(&world.store, ticket, JobKind::Diagnose, None, None);
    // A started job that has not ended counts as $0 too, and the brake sees it.
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let running = world.store.new_job(run, ticket, JobKind::Diagnose).unwrap();
    world.store.set_job_handle(running.id, "job").unwrap();
    // A bare not-started log also produces the explicit not-started reason.
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job(job.id, JobState::Failed, "not started", None)
        .unwrap();
    // An explicit not-started log is excluded, while an unknown start remains.
    let never = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job(
            never.id,
            JobState::Failed,
            "not started: no usable model",
            None,
        )
        .unwrap();
    // A runner refusal records the reason even when its log has no prefix.
    let refused = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job_using(
            refused.id,
            JobState::Failed,
            "this host refuses harness fiber: it is not started",
            None,
            &Usage {
                failure: Some("not started".to_string()),
                ..Usage::default()
            },
        )
        .unwrap();
    // A stopped job with no handle or harness may still have run.
    let unknown = world.store.new_job(run, ticket, JobKind::Fix).unwrap();
    world
        .store
        .finish_job(unknown.id, JobState::Failed, "stopped", None)
        .unwrap();
    // A job stopped before its handle was stored still ran on its harness:
    // it is counted, under that runner.
    let stopped = world.store.new_job(run, ticket, JobKind::Fix).unwrap();
    let usage = Usage {
        harness: Some("claude".to_string()),
        ..Usage::default()
    };
    world
        .store
        .finish_job_using(stopped.id, JobState::Failed, "stopped", None, &usage)
        .unwrap();
    world.store.end_run(run, "done").unwrap();
    // A build on `fiber` that reported no usage, and a costless build ended
    // before `cost_source` was kept.
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    for _ in 0..2 {
        let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
        world.store.set_job_handle(job.id, "job").unwrap();
        let usage = Usage {
            harness: Some("fiber".to_string()),
            ..Usage::default()
        };
        world
            .store
            .finish_job_using(job.id, JobState::Failed, "lost", None, &usage)
            .unwrap();
    }
    world.store.end_run(run, "done").unwrap();
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    let source: Vec<Option<String>> = db
        .prepare("SELECT cost_source FROM jobs WHERE harness = 'fiber'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(source, vec![Some("none".to_string()); 2]);
    db.execute(
        "UPDATE jobs SET cost_source = NULL WHERE id = (SELECT MAX(id) FROM jobs WHERE harness = 'fiber')",
        [],
    )
    .unwrap();

    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["jobs_without_cost"],
        json!({
            "build": {
                "unknown": {"count": 2, "before_source": 0},
                "fiber": {"count": 2, "before_source": 1},
            },
            "diagnose": {"unknown": {"count": 1, "before_source": 0}},
            "fix": {"claude": {"count": 1, "before_source": 0}, "unknown": {"count": 1, "before_source": 0}},
        })
    );
    // The two builds have a costed build to take a median from; both
    // diagnoses have none.
    assert_eq!(status.value["jobs_at_zero"], json!({"diagnose": 2}));
    assert!(
        status
            .text
            .contains("jobs_without_cost: build\tfiber\t2 without cost (1 before cost_source)"),
        "{}",
        status.text
    );
    assert!(
        status.text.contains("jobs_at_zero: diagnose\t2"),
        "{}",
        status.text
    );
    assert!(
        !status.text.contains("jobs_at_zero: build"),
        "{}",
        status.text
    );
}

/// The merged tickets' side is counted the same way: their uncosted jobs
/// take the median of their step, so a candidate at $0.50 under `FACTOR`
/// times a $1 median is not past it.
#[test]
fn merged_tickets_estimate_their_jobs_with_no_cost() {
    let world = World::new("brake-merged-estimate");
    // The costed builds the median is taken over: five at $1 on a ticket not
    // merged, enough that the candidates below do not move it.
    let sample = world.ticket("sample", TicketKind::Task);
    for _ in 0..5 {
        spent_on(
            &world.store,
            sample,
            JobKind::Build,
            Some(Tier::Normal),
            Some(1.0),
        );
    }
    // Three merged tickets whose build recorded no cost: each is $1.
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent_on(
            &world.store,
            merged,
            JobKind::Build,
            Some(Tier::Normal),
            None,
        );
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    let within = world.ticket("within", TicketKind::Task);
    spent_on(
        &world.store,
        within,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR - 0.5),
    );
    assert_eq!(braked(&world, within), None);

    let past = world.ticket("past", TicketKind::Task);
    spent_on(
        &world.store,
        past,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR + 0.5),
    );
    let stop = braked(&world, past).unwrap();
    assert_eq!(stop["median_cost_usd"], 1.0);
}

#[test]
fn the_spend_brake_counts_cost_not_tokens() {
    let world = World::new("brake-cost");
    let spent = |id: TicketId, tokens: u64, cost_usd: f64, cost_estimated: bool| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        let usage = Usage {
            cost_usd: Some(cost_usd),
            cost_estimated: Some(cost_estimated),
            ..Usage::default()
        };
        world
            .store
            .finish_job_using(job.id, JobState::Succeeded, "log", Some(tokens), &usage)
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 100, 1.0, false);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    let brake = |id| {
        let mut medians = yard::dispatcher::Medians::new();
        yard::dispatcher::brake(&world.store, id, &mut medians, SPEND_FACTOR).unwrap()
    };
    // Ten times the median's tokens, but cheap: cost decides.
    let long = world.ticket("long", TicketKind::Task);
    spent(long, 1_000, 2.0, false);
    assert!(!brake(long));

    // Few tokens, but dear, a quarter of it estimated.
    let quarter = (FACTOR + 1.0) / 4.0;
    let dear = world.ticket("dear", TicketKind::Task);
    spent(dear, 50, 3.0 * quarter, false);
    spent(dear, 10, quarter, true);
    assert!(brake(dear));
    let events = world.store.events(dear).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["measure"], "cost");
    assert_eq!(stop.payload["cost_usd"], FACTOR + 1.0);
    assert_eq!(stop.payload["median_cost_usd"], 1.0);
    assert_eq!(stop.payload["estimated_share"], 0.25);
    assert_eq!(stop.payload["tokens"], 60);
    assert_eq!(stop.payload["median_tokens"], 100);
}

/// Three merged tickets, each one build job of 100 tokens and `median_cost`
/// dollars, and a closure that spends on a ticket.
fn costed_merges(world: &World, median_cost: f64) -> impl Fn(TicketId, Option<u64>, Usage) + '_ {
    let spent = move |id: TicketId, tokens: Option<u64>, usage: Usage| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world.store.set_job_handle(job.id, "job").unwrap();
        world
            .store
            .finish_job_using(job.id, JobState::Succeeded, "log", tokens, &usage)
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        let usage = Usage {
            cost_usd: Some(median_cost),
            cost_estimated: Some(false),
            ..Usage::default()
        };
        spent(merged, Some(100), usage);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    spent
}

pub(super) fn paid(cost_usd: f64) -> Usage {
    Usage {
        cost_usd: Some(cost_usd),
        cost_estimated: Some(false),
        ..Usage::default()
    }
}

#[test]
fn a_zero_dollar_median_stops_a_ticket_that_spent_anything() {
    let world = World::new("brake-zero");
    let spent = costed_merges(&world, 0.0);
    let brake = |id| {
        let mut medians = yard::dispatcher::Medians::new();
        yard::dispatcher::brake(&world.store, id, &mut medians, SPEND_FACTOR).unwrap()
    };
    let free = world.ticket("free", TicketKind::Task);
    spent(free, Some(100), paid(0.0));
    assert!(!brake(free));

    let dear = world.ticket("dear", TicketKind::Task);
    spent(dear, Some(100), paid(4.0));
    assert!(brake(dear));
    let events = world.store.events(dear).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.payload["measure"], "cost");
    assert_eq!(stop.payload["median_cost_usd"], 0.0);
}

#[test]
fn a_cost_with_no_estimated_flag_counts_toward_the_estimated_share() {
    let world = World::new("brake-unflagged");
    let spent = costed_merges(&world, 1.0);
    let share = |id| {
        let mut medians = yard::dispatcher::Medians::new();
        assert!(yard::dispatcher::brake(&world.store, id, &mut medians, SPEND_FACTOR).unwrap());
        let events = world.store.events(id).unwrap();
        events.last().unwrap().payload["estimated_share"]
            .as_f64()
            .unwrap()
    };
    let unflagged = world.ticket("unflagged", TicketKind::Task);
    let usage = Usage {
        cost_usd: Some(FACTOR + 1.0),
        ..Usage::default()
    };
    spent(unflagged, Some(100), usage);
    assert!(share(unflagged) > 0.0);

    let exact = world.ticket("exact", TicketKind::Task);
    spent(exact, Some(100), paid(FACTOR + 1.0));
    assert_eq!(share(exact), 0.0);
}

#[test]
fn a_model_job_with_no_cost_counts_at_the_median_whatever_tokens_it_recorded() {
    let world = World::new("brake-uncosted");
    let spent = costed_merges(&world, 1.0);
    // One job costs $0.50 under `FACTOR` times the median; the other ended
    // with no usage at all and counts at the build median, $1.
    let bare = world.ticket("bare", TicketKind::Task);
    spent(bare, Some(1_000), paid(FACTOR - 0.5));
    spent(bare, None, Usage::default());
    let stop = braked(&world, bare).unwrap();
    assert_eq!(stop["measure"], "cost");
    assert_eq!(stop["cost_usd"], FACTOR + 0.5);
    assert_eq!(stop["estimated_jobs"], 1);

    // A record that gave input but not output has no cost either.
    let half = world.ticket("half", TicketKind::Task);
    spent(half, Some(1_000), paid(FACTOR - 0.5));
    let only_input = Usage {
        input_tokens: Some(5),
        ..Usage::default()
    };
    spent(half, None, only_input);
    assert_eq!(braked(&world, half).unwrap()["estimated_jobs"], 1);
}

#[test]
fn the_brake_at_a_job_boundary_does_not_count_the_reserved_job() {
    let world = World::new("brake-boundary");
    let spent = costed_merges(&world, 1.0);
    // $0.50 under `FACTOR` times a median of $1: not past it.
    let t = world.ticket("t", TicketKind::Task);
    spent(t, Some(1_000), paid(FACTOR - 0.5));
    // The conductor reserves the next job before it asks the brake.
    let run = world.store.start_run(t, "lane-host").unwrap();
    world.store.new_job(run, t, JobKind::Build).unwrap();
    assert_eq!(
        braked(&world, t),
        None,
        "the brake counted the job that has not started"
    );

    // A job that started and gave no cost yet counts at the median.
    let u = world.ticket("u", TicketKind::Task);
    spent(u, Some(1_000), paid(FACTOR - 0.5));
    let run = world.store.start_run(u, "lane-host").unwrap();
    let running = world.store.new_job(run, u, JobKind::Build).unwrap();
    world.store.set_job_handle(running.id, "job-1").unwrap();
    let stop = braked(&world, u).unwrap();
    assert_eq!(stop["cost_usd"], FACTOR + 0.5);
    assert_eq!(stop["estimated_jobs"], 1);
}

#[test]
fn the_spend_brake_compares_a_ticket_with_its_own_repos_median() {
    let world = World::new("brake-repo");
    let spent = |id: TicketId, tokens: u64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job(job.id, JobState::Succeeded, "log", Some(tokens))
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 100);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    let new = NewTicket {
        github_issue: None,
        repo: "example/large".to_string(),
        title: "large".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let large = world.store.new_ticket(&new).unwrap().id;
    spent(large, 1_000);

    // The other repo has no merged tickets, so it has no median to pass.
    let mut medians = yard::dispatcher::Medians::new();
    assert!(!yard::dispatcher::brake(&world.store, large, &mut medians, SPEND_FACTOR).unwrap());
    let events = world.store.events(large).unwrap();
    assert!(events.iter().all(|event| event.name != "spend.stopped"));
}

/// A ticket waiting on the CI of a rerun that the spend brake stops at
/// admission carries what the pass was about to do, as one the conductor
/// stops does (repos.md, `rerun_failed_checks`; t-847).
#[test]
fn the_admission_brake_notes_the_ci_fix_round_a_failed_rerun_would_get() {
    let mut world = World::new("brake-ci-fix-note");
    merged_at_a_dollar(&world);
    for merged in 1..=3 {
        world.store.close_ticket(TicketId(merged)).unwrap();
    }
    let waiting = world.ticket("waiting", TicketKind::Task);
    spent_on(
        &world.store,
        waiting,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR + 0.5),
    );
    for (name, payload) in [
        ("push.done", json!({"commit": "c1"})),
        (
            "wait_ci.rerun",
            json!({"commit": "c1", "tests": [], "checks": ["ci", "lint"], "runs": []}),
        ),
    ] {
        world.store.append_event(waiting, name, &payload).unwrap();
    }
    // A ticket with no rerun on its head has nothing to note.
    let plain = world.ticket("plain", TicketKind::Task);
    spent_on(
        &world.store,
        plain,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR + 0.5),
    );

    assert_eq!(world.tick(), Vec::<TicketId>::new());
    let events = world.store.events(waiting).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(
        stop.payload["note"],
        "(was about to send a CI fix round for ci, lint)"
    );
    let events = world.store.events(plain).unwrap();
    assert_eq!(events.last().unwrap().name, "spend.stopped");
    assert!(events.last().unwrap().payload.get("note").is_none());
}
