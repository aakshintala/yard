//! The monthly limit and the price (machines.md section 4, "At the limit").

use super::*;
use crate::service::machines::cost::Money;
use crate::values::constants::PLACED;

/// The first of the month after [`START`], in UTC: 1972-10-01.
const NEXT_MONTH: i64 = START + 4 * DAY;

impl World {
    /// Up at a dollar an hour since [`START`], with `limit` dollars a month.
    /// Ten minutes of them are kept for the wake that saves the disk.
    fn held_to(limit: f64) -> (World, Arc<Connection>) {
        let mut world = World::new(UP, "a ticket needs it", State::Stopped);
        world.agree(limit);
        world.price(1.0);
        world.ends_jobs.store(true, Ordering::SeqCst);
        world.look();
        world.fake.set_state("m-rented-1", State::Up);
        let connection = world.connect();
        world.after(MINUTE);
        (world, connection)
    }

    /// The person's yes to a dollar an hour and `limit` dollars a month.
    fn agree(&self, limit: f64) {
        let mut row = self.row();
        (row.hourly_price, row.monthly_limit) = (1.0, limit);
        self.store.update_machine_yes(&row).unwrap();
    }

    fn spent(&self) -> f64 {
        let watch = self.store.machine_watch(1).unwrap();
        let money = Money::of(&self.store, &self.config, &self.row(), &watch, self.now());
        money.unwrap().spent()
    }

    /// The machine stopped at the service, and yard has read so.
    fn slept(&self, worker: &Arc<Connection>) {
        self.shared.workers.remove(worker);
        self.fake.set_state("m-rented-1", State::Stopped);
        self.after(MINUTE);
    }

    /// Every alert ever raised that says `words`.
    fn told(&self, words: &str) -> Vec<String> {
        testing::connection(&self.store)
            .prepare("SELECT card FROM role_alerts WHERE instr(card, ?1) > 0")
            .unwrap()
            .query_map([words], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }
}

/// A job must lose no work to the limit, and the machine must not cost a cent
/// more: jobs, disk, machine, in this order and in time.
#[test]
fn the_limit_ends_the_jobs_then_the_machine_before_the_money_does() {
    let (world, _worker) = World::held_to(3.0);
    let ticket = world.job();
    world.run(2 * HOUR + 35 * MINUTE);
    assert_eq!((world.jobs(), world.sent("stop")), (1, 0));
    assert!(
        world.deadline() <= START + 3 * HOUR,
        "the service lets it on"
    );
    world.after(4 * MINUTE);
    assert_eq!((world.jobs(), world.sent("stop")), (0, 1));
    assert_eq!(world.prepares.load(Ordering::SeqCst), 1);
    assert_eq!(world.store.jobs(ticket).unwrap().len(), 1);
    assert!(world.spent() < 3.0, "{}", world.spent());
    let limit = "its monthly limit is reached".to_string();
    assert_eq!(world.wants(), (ASLEEP.into(), limit));
}

/// The service holds the limit when yard is gone.
#[test]
fn a_machine_stops_before_its_limit_with_yardd_stopped() {
    let (world, _worker) = World::held_to(3.0);
    world.job();
    world.run(2 * HOUR);
    world.wait(45 * MINUTE);
    assert_eq!(world.at_service().state, State::Up);
    world.wait(4 * MINUTE);
    assert_eq!(world.at_service().state, State::Stopped);
    assert_eq!(world.sent("stop"), 0);
}

/// Less money by half a minute is less money: the deadline at the service
/// comes forward at the next look, though none is due and no price is read.
#[test]
fn a_deadline_past_the_money_comes_forward_at_once() {
    // Half a minute at a dollar an hour.
    let little = 0.5 / 60.0;
    for (by_figure, priced) in [(true, true), (false, true), (false, false)] {
        let (world, _worker) = World::held_to(3.0);
        world.job();
        world.run(HOUR + 30 * MINUTE);
        let before = world.deadline();
        assert!(before <= START + 170 * MINUTE, "held by the money");
        let mut watch = world.store.machine_watch(1).unwrap();
        // The next look is no ten minutes after the last move.
        watch.deadline_moved_at = Some(world.now());
        watch.cost_asked_at = by_figure.then_some(0);
        world.store.put_machine_watch(1, &watch).unwrap();
        match by_figure {
            // At the next look an hour and 32 minutes have run.
            true => world.fake.set_cost(Ok(Some(92.0 / 60.0 + little))),
            false => world.agree(3.0 - little),
        }
        if !priced {
            world.fake.set_limits(Err(Failure::NoAnswer));
        }
        world.after(MINUTE);
        let moved = before - world.deadline();
        assert!(
            (29_000..=31_000).contains(&moved),
            "by figure {by_figure}, priced {priced}: {moved}"
        );
        let sent = world.sent("set_deadline");
        world.after(MINUTE);
        assert_eq!(world.sent("set_deadline"), sent, "sent again");
    }
}

/// What a start was charged stays counted when the service drops its charge.
#[test]
fn a_dropped_start_charge_leaves_the_starts_before_it_counted() {
    let world = World::new(UP, "a ticket needs it", State::Stopped);
    world.agree(20.0);
    world.price(1.0);
    world.fake.set_cost(Err(Failure::NoAnswer));
    world.fake.charge_starts(2.0);
    world.look();
    assert_eq!(world.sent("start"), 1);
    world.fake.charge_starts(0.0);
    world.after(MINUTE);
    // With the minute it ran.
    let more = world.spent() - (2.0 + 1.0 / 60.0);
    assert!(more.abs() < 1e-9, "{}", world.spent());
}

/// One alert a month, though the tickets go on waiting and yardd restarts. It
/// says what was spent, who waits and what lets them go on.
#[test]
fn the_person_is_told_of_the_limit_once_a_month() {
    let (mut world, worker) = World::held_to(3.0);
    let ticket = world.job();
    world.fake.set_cost(Ok(None));
    let placed = serde_json::json!({"host": HOST});
    world.store.append_event(ticket, PLACED, &placed).unwrap();
    world.run(3 * HOUR);
    world.slept(&worker);
    world.restart();
    world.run(HOUR);
    let told = world.told("has used $2.69 of its $3 limit");
    assert_eq!(told.len(), 1, "{told:#?}");
    for words in [&*ticket.to_string(), "1972-10-01", "monthly_limit_usd"] {
        assert!(told[0].contains(words), "{words}: {}", told[0]);
    }
    assert_eq!(world.alerts().len(), 1, "{:?}", world.alerts());
    // The next month's money ends it.
    world.after(NEXT_MONTH - world.now());
    assert!(world.alerts().is_empty(), "{:?}", world.alerts());
}

/// A machine at its limit is started by no need before there is money again:
/// the first of the next month, or a yes to a higher limit.
#[test]
fn only_new_money_starts_a_machine_at_its_limit() {
    for higher in [false, true] {
        let (world, worker) = World::held_to(3.0);
        world.run(3 * HOUR);
        world.slept(&worker);
        world.asks();
        world.run(HOUR);
        assert_eq!(world.sent("start"), 1, "higher {higher}");
        match higher {
            true => world.agree(10.0),
            false => {
                world.after(NEXT_MONTH - HOUR - world.now());
                assert_eq!(world.sent("start"), 1, "an hour early");
            }
        }
        world.after(HOUR);
        assert_eq!(world.sent("start"), 2, "higher {higher}");
    }
}

/// The higher count holds the limit, and one that is far off is told once. One
/// that can't be read leaves yard's own.
#[test]
fn the_services_higher_figure_ends_the_money_sooner() {
    let (world, _worker) = World::held_to(6.0);
    world.job();
    world.fake.set_cost(Err(Failure::NoAnswer));
    world.run(2 * HOUR);
    assert!((world.spent() - 2.0).abs() < 0.1, "{}", world.spent());
    world.fake.set_cost(Ok(Some(5.0)));
    world.run(105 * MINUTE);
    assert_eq!(world.wants().0, ASLEEP);
    assert_eq!(world.told("yard counts").len(), 1);
}

/// Counts that go on differing are told of once in each month, though nobody
/// closed the alert of the month before.
#[test]
fn counts_that_differ_are_told_once_in_each_month() {
    let (mut world, _worker) = World::held_to(1000.0);
    // Money for the machine to be up past the month's end.
    let host = world.config.hosts.get_mut(HOST).unwrap();
    host.rented.as_mut().unwrap().monthly_limit_usd.0 = 1000.0;
    world.job();
    world.fake.set_cost(Ok(Some(500.0)));
    world.run(3 * HOUR);
    assert_eq!(world.told("yard counts").len(), 1);
    world.run(NEXT_MONTH - world.now() + 3 * HOUR);
    assert_eq!(world.told("yard counts").len(), 2);
    assert_eq!(world.alerts().len(), 1, "{:?}", world.alerts());
}

/// A rise is counted from the last time the price was read, not from when it
/// was noticed, and stops the machine in the middle of a job.
#[test]
fn a_price_rise_mid_run_counts_and_stops_the_machine() {
    let (world, _worker) = World::held_to(20.0);
    world.job();
    world.run(HOUR);
    let before = world
        .store
        .machine_watch(1)
        .unwrap()
        .deadline_moved_at
        .unwrap();
    world.price(3.0);
    world.after(before + 10 * MINUTE - world.now());
    assert_eq!((world.jobs(), world.sent("stop")), (0, 1));
    let hours = |from: i64, to: i64| (to - from) as f64 / HOUR as f64;
    let counted = hours(START, before) + 3.0 * hours(before, world.now());
    assert!((world.spent() - counted).abs() < 0.001, "{}", world.spent());
    let ask = world.store.open_machine_ask(KeepItem::Spend, HOST).unwrap();
    assert!(ask.is_some(), "no new yes was asked for");
}
