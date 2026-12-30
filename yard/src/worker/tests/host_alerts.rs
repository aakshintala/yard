//! The host card and host alerts after a restart.

use super::*;
use crate::ports::clock::{Clock, fake::FakeClock};

fn assert_host_alert_waits_for_sweep(store: &Store, clock: &FakeClock, post: i64) {
    assert!(store.activations(None, None).unwrap().is_empty());
    let wait = 600_000 - store.now().0.rem_euclid(600_000);
    clock.advance(Duration::from_millis(wait as u64));
    store.sweep_alerts().unwrap();
    let [activation] = store.activations(None, None).unwrap().try_into().unwrap();
    let subject = activation.subject().unwrap();
    assert_eq!(subject.kind, crate::store::SubjectKind::Alerts);
    assert_eq!(
        store.alert_batch_members(subject.id.unwrap()).unwrap(),
        vec![post]
    );
}

#[test]
fn after_a_restart_a_host_with_a_placed_ticket_is_down_from_the_start_and_alerts_once() {
    use crate::service::hosts::{alert_down, down_since, forget};
    let dir = temp_dir("down-since");
    let shared = Shared::new(1);
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(config.park_routing());
    let started = shared.workers.started();
    // No ticket placed and its worker never connected: not down.
    assert_eq!(
        down_since(&store, &config, &shared, "lane-host").unwrap(),
        None
    );

    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    assert_eq!(
        down_since(&store, &config, &shared, "lane-host").unwrap(),
        Some(started)
    );

    let alerts = || {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: "owner",
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .len()
    };
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, started + alert_ms - 1);
    assert_eq!(alerts(), 0);
    alert_down(&store, &config, &shared, started + alert_ms);
    alert_down(&store, &config, &shared, started + alert_ms + 1);
    assert_eq!(alerts(), 1);

    // With no ack since the start, forget waits out a lease from the start
    // and says when it may run.
    let refused = forget(
        &store,
        &config,
        &shared,
        "lane-host",
        "switchyard",
        started + 1,
    )
    .unwrap_err();
    let allowed = started + config.service.worker_lease_secs as i64 * 1000 + 60_000;
    assert!(refused.contains(&allowed.to_string()), "{refused}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_host_card_closes_when_a_worker_for_the_host_registers() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-card-closes");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(crate::store::testing::routing());
    let started = shared.workers.started();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, started + alert_ms);
    let root = store
        .open_card("host lane-host")
        .unwrap()
        .expect("an open host card");
    let card = store.post(root).unwrap();
    assert!(
        card.body
            .starts_with("Lane-host has been unreachable since "),
        "{}",
        card.body
    );
    assert!(card.body.contains("1 ticket waits on it."), "{}", card.body);
    // Switchyard has no waiter and no activation: the owner has it at once
    // (console-api.md Amendment 15).
    assert!(
        card.body
            .contains("Switchyard would have had this and is not running."),
        "{}",
        card.body
    );
    let all = format!("{}\n{}", card.body, card.detail.clone().unwrap_or_default());
    assert!(all.contains("Ask switchyard: "), "{all}");
    assert!(!card.body.contains("yard host forget"), "{}", card.body);

    let (_stream, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    wait_until("the worker to register", || {
        shared.workers.get("lane-host").is_some()
    });
    alert_down(&store, &config, &shared, started + alert_ms + 1);
    let topic = store.topic(root).unwrap();
    assert!(!topic.open, "the card closed");
    assert_eq!(
        topic.replies.last().unwrap().body,
        "Lane-host is reachable again"
    );
    assert_eq!(store.open_card("host lane-host").unwrap(), None);
    let _ = fs::remove_dir_all(&dir);
}

/// console-api.md Amendment 15: a `yard wait` from the host that is down
/// does not make its role reachable, so with no activation to start the
/// owner gets the card at once; a waiter elsewhere gets the role the alert.
#[test]
fn a_host_alert_goes_to_the_owner_when_the_roles_only_waiter_is_on_that_host() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-away");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(crate::store::testing::routing());
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    let registered = |shared: &Shared| {
        wait_until("the worker to register", || {
            shared.workers.get("lane-host").is_some()
        });
    };
    let drop_worker = |shared: &Shared| {
        let connection = shared.workers.get("lane-host").unwrap();
        shared.workers.remove(&connection);
        shared.workers.down_since("lane-host").unwrap()
    };
    let alerts_to = |to: &str| {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: to,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd" && post.addressee == to)
            .collect::<Vec<_>>()
    };

    let (_first, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    registered(&shared);
    assert_eq!(
        shared.workers.addr("lane-host").as_deref(),
        Some("127.0.0.1")
    );
    let since = drop_worker(&shared);
    let on_host = store
        .waiter_opened("switchyard", Some("127.0.0.1"))
        .unwrap();
    alert_down(&store, &config, &shared, since + alert_ms);
    let [card] = alerts_to("owner").try_into().unwrap();
    assert!(
        card.body
            .starts_with("Lane-host has been unreachable since "),
        "{}",
        card.body
    );
    assert!(
        card.body
            .contains("Switchyard would have had this and is not running."),
        "{}",
        card.body
    );
    assert!(alerts_to("switchyard").is_empty());
    store.waiter_closed(on_host).unwrap();

    // Back, and down again, with switchyard waiting from elsewhere.
    let (_second, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    registered(&shared);
    alert_down(&store, &config, &shared, since + alert_ms + 1);
    assert!(
        !store.topic(card.id).unwrap().open,
        "the owner's card closed"
    );
    let since = drop_worker(&shared);
    store.waiter_opened("switchyard", Some("10.0.0.9")).unwrap();
    alert_down(&store, &config, &shared, since + alert_ms);
    let [alert] = alerts_to("switchyard").try_into().unwrap();
    assert!(
        alert
            .body
            .starts_with("Lane-host has been unreachable since "),
        "{}",
        alert.body
    );
    assert!(!alert.body.contains("would have had"), "{}", alert.body);
    assert_eq!(alerts_to("owner").len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// A config whose control host (`[service] host`) runs in `yardd`, with
/// `switchyard` activating on a day's budget: an activation can start for it
/// whichever worker host is down.
fn config_with_switchyard_activating(dir: &Path, listen: &str) -> Config {
    let charter = dir.join("switchyard.md");
    fs::write(&charter, "# Switchyard\n## May decide\n").unwrap();
    let text = yard_text(dir, listen).replacen(
        "# The host, from [hosts], yardd runs conductor passes on.\nhost = \"lane-host\"",
        "host = \"control\"",
        1,
    ) + &format!(
        "\n[hosts.control]\nlanes = 1\nbuilds = 1\n\n[roles.switchyard]\ncharter = {:?}\n\
         model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\
         max_tokens_per_day = 100000000\n",
        charter.display().to_string()
    );
    crate::config::testing::parse(
        &crate::config::testing::team_alerts(&(text + &crate::config::testing::authority(dir))),
        dir,
    )
    .unwrap()
}

/// console-api.md Amendment 15: a host's alert goes to the role when the
/// role's only waiter is on that host but an activation can start for it.
#[test]
fn a_host_alert_goes_to_the_role_when_its_only_waiter_is_on_that_host_and_it_can_start() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-away-activation");
    let shared = Arc::new(Shared::new(1));
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    let config = config_with_switchyard_activating(&dir, &addr);
    let listener = Listener {
        config: crate::config::Live::from(config.clone()),
        yard: yard_binary(),
        shared: shared.clone(),
        silence: crate::service::workers::SILENCE,
        register_timeout: crate::service::workers::REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let clock = Arc::new(FakeClock::new(SystemClock.now()));
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(config.park_routing());
    let alert_ms = config.service.host_alert_secs as i64 * 1000;

    let (_stream, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    wait_until("the worker to register", || {
        shared.workers.get("lane-host").is_some()
    });
    let connection = shared.workers.get("lane-host").unwrap();
    shared.workers.remove(&connection);
    let since = shared.workers.down_since("lane-host").unwrap();
    // The role's only waiter is on the host that is down.
    store
        .waiter_opened("switchyard", Some("127.0.0.1"))
        .unwrap();
    alert_down(&store, &config, &shared, since + alert_ms);
    let to = |to: &str| {
        store
            .read_posts(&crate::store::PostFilter {
                addressee: to,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd" && post.addressee == to)
            .collect::<Vec<_>>()
    };
    let [alert] = to("switchyard").try_into().unwrap();
    assert!(!alert.body.contains("would have had"), "{}", alert.body);
    assert!(to("owner").is_empty());
    assert_host_alert_waits_for_sweep(&store, &clock, alert.id);
    let _ = fs::remove_dir_all(&dir);
}

/// The control host's worker can be down while its local activation runner
/// remains available, so the alert still reaches the role.
#[test]
fn a_host_alert_goes_to_the_owner_when_the_control_hosts_worker_is_down() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-runner-down");
    let shared = Shared::new(1);
    // `lane-host` is both the host that is down and the control host.
    let mut config = config_with_switchyard_activating(&dir, "127.0.0.1:1");
    config.service.host = "lane-host".to_string();
    let clock = Arc::new(FakeClock::new(SystemClock.now()));
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(config.park_routing());
    place_ticket_on(&store, "lane-host");
    let started = shared.workers.started();
    alert_down(
        &store,
        &config,
        &shared,
        started + config.service.host_alert_secs as i64 * 1000,
    );
    assert_eq!(store.open_card("host lane-host").unwrap(), None);
    let alerts = store
        .read_posts(&crate::store::PostFilter {
            addressee: "switchyard",
            after: 0,
            kind: Some(crate::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].body.contains("unreachable"));
    assert_host_alert_waits_for_sweep(&store, &clock, alerts[0].id);
    let _ = fs::remove_dir_all(&dir);
}

/// After `yardd` restarts, a down host's worker has not registered, so its
/// address is not known: a waiter from any address does not count, and the
/// owner gets the card at once.
#[test]
fn a_host_alert_after_a_restart_does_not_count_a_waiter_from_an_address() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-restart-away");
    let shared = Shared::new(1);
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(crate::store::testing::routing());
    place_ticket_on(&store, "lane-host");
    store.waiter_opened("switchyard", Some("10.0.0.9")).unwrap();
    assert_eq!(shared.workers.addr("lane-host"), None);
    let started = shared.workers.started();
    alert_down(
        &store,
        &config,
        &shared,
        started + config.service.host_alert_secs as i64 * 1000,
    );
    let card = store
        .open_card("host lane-host")
        .unwrap()
        .map(|root| store.post(root).unwrap())
        .expect("an open host card");
    assert_eq!(card.addressee, "owner");
    assert!(
        card.body
            .contains("Switchyard would have had this and is not running."),
        "{}",
        card.body
    );
    let _ = fs::remove_dir_all(&dir);
}

/// A host's alert calls the role that forgets the host by its display name
/// only on the owner's card: the taking role's alert and each copy leave out
/// the lines written to the owner, where the name is.
#[test]
fn a_host_alert_names_the_role_by_its_display_name_only_to_the_owner() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-display-name");
    let shared = Shared::new(1);
    let mut config = yard_config(&dir, "127.0.0.1:1");
    config.alerts.host = crate::config::RoleList::of(&["switchyard", "surveyor"]);
    let mut routing = config.park_routing();
    routing.set_up = crate::store::testing::routing().set_up;
    let clock = Arc::new(FakeClock::new(SystemClock.now()));
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(routing);
    store
        .set_role_name("switchyard", "Lantern", &["switchyard", "surveyor"])
        .unwrap();
    place_ticket_on(&store, "lane-host");
    store.waiter_opened("switchyard", None).unwrap();
    let down = shared.workers.started() + config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, down);
    for role in ["switchyard", "surveyor"] {
        let posts = store
            .read_posts(&crate::store::PostFilter {
                addressee: role,
                after: 0,
                kind: Some(crate::store::PostKind::Alert),
                open_questions: false,
            })
            .unwrap();
        let [alert] = posts.try_into().unwrap();
        assert_eq!(alert.addressee, role);
        let all = format!("{}\n{}", alert.body, alert.detail.unwrap_or_default());
        assert!(all.contains("Lane-host has been unreachable"), "{all}");
        assert!(!all.contains("Lantern"), "{role}: {all}");
        assert!(!all.contains("forgets it"), "{role}: {all}");
    }
    // Renamed before the owner's card is written, which has the new name.
    store
        .set_role_name("switchyard", "Beacon", &["switchyard", "surveyor"])
        .unwrap();
    clock.advance(Duration::from_secs(60 * 60));
    let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    assert_eq!(card.addressee, "owner");
    let all = format!("{}\n{}", card.body, card.detail.unwrap_or_default());
    assert!(all.contains("Beacon forgets it."), "{all}");
    let _ = fs::remove_dir_all(&dir);
}

/// A host's alert names the host, though the redactor masks its name for
/// GitHub, on the role's alert and on the owner's card. A Tailscale name is
/// masked by its suffix as well as by being configured.
#[test]
fn a_dead_host_is_named_in_the_roles_alert_and_the_owners() {
    for host in ["lane-host", "lane-host.example.ts.net"] {
        dead_host_is_named(host);
    }
}

fn dead_host_is_named(host: &str) {
    use crate::ports::github::redact::Known;
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-named");
    let shared = Shared::new(1);
    let text = yard_text(&dir, "127.0.0.1:1").replacen(
        "[hosts.lane-host]",
        &format!("[hosts.{host:?}]"),
        1,
    );
    let config = Config::parse(&text, &dir).unwrap();
    let clock = Arc::new(FakeClock::new(SystemClock.now()));
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(crate::store::testing::routing())
        .with_redactor(Known::new(vec![], None, vec![host.to_string()]));
    // What goes to GitHub still masks it.
    let port = Known::new(vec![], None, vec![host.to_string()]);
    assert_eq!(port.redact(host, &[], &|_| false).unwrap(), "[host]");
    place_ticket_on(&store, host);
    store.waiter_opened("switchyard", None).unwrap();
    let down = shared.workers.started() + config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, down);
    let [alert] = store
        .read_posts(&crate::store::PostFilter {
            addressee: "switchyard",
            after: 0,
            kind: Some(crate::store::PostKind::Alert),
            open_questions: false,
        })
        .unwrap()
        .try_into()
        .unwrap();
    clock.advance(Duration::from_secs(60 * 60));
    let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
    assert_eq!(card.addressee, "owner");
    for post in [alert, card] {
        assert!(
            post.body
                .starts_with(&format!("L{} has been unreachable since ", &host[1..])),
            "{}",
            post.body
        );
        let all = format!("{}\n{}", post.body, post.detail.unwrap_or_default());
        assert!(!all.contains("[host]"), "{all}");
    }
    let _ = fs::remove_dir_all(&dir);
}

/// With only `coordinator` set up, the host card names it where it would name
/// the default role, and neither of the roles this install does not have.
#[test]
fn a_host_card_names_the_set_up_role_in_place_of_one_that_is_not() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-alert-coordinator");
    let shared = Shared::new(1);
    let config = yard_config(&dir, "127.0.0.1:1");
    let mut routing = config.park_routing();
    routing.set_up = vec!["coordinator".to_string()];
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(routing);
    place_ticket_on(&store, "lane-host");
    let down = shared.workers.started() + config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, down);
    let root = store.open_card("host lane-host").unwrap().expect("a card");
    let card = store.post(root).unwrap();
    let all = format!("{}\n{}", card.body, card.detail.unwrap_or_default());
    assert!(all.contains("No role is set up for this."), "{all}");
    assert!(
        all.contains("If it is gone, coordinator forgets it."),
        "{all}"
    );
    assert!(all.contains("Ask coordinator: "), "{all}");
    assert!(!all.contains("Switchyard"), "{all}");
    assert!(!all.contains("Surveyor"), "{all}");
    let _ = fs::remove_dir_all(&dir);
}

/// A wait the last `yardd` left open is not connected after a restart, not
/// even for the grace a returned wait has.
#[test]
fn a_wait_left_open_by_the_last_run_does_not_count_after_a_restart() {
    let dir = temp_dir("waiters-restart");
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(config.park_routing());
    store.waiter_opened("switchyard", None).unwrap();
    assert!(store.connected("switchyard", None).unwrap());
    store.waiters_reset().unwrap();
    assert!(!store.connected("switchyard", None).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

/// A ticket placed on `host`, so it reads as down while no worker is there.
fn place_ticket_on(store: &Store, host: &str) {
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    store
        .append_event(
            ticket,
            crate::dispatcher::PLACED,
            &serde_json::json!({ "host": host }),
        )
        .unwrap();
}

#[test]
fn the_host_card_stands_after_a_restart_while_no_worker_has_registered() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-card-restart");
    let shared = Shared::new(1);
    let config = yard_config(&dir, "127.0.0.1:1");
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(config.park_routing());
    // A card from before the restart; no ticket is placed on the host now
    // and no worker has connected, so the host reads as not down.
    let card = crate::store::cards::host_card(
        "lane-host",
        false,
        crate::types::Timestamp(1),
        crate::types::Timestamp(2),
        1,
        Some("switchyard"),
        &Default::default(),
    )
    .keyed("host lane-host");
    let root = store
        .write_card(crate::store::PostKind::Alert, "owner", None, None, &card)
        .unwrap()
        .id;
    let started = shared.workers.started();
    alert_down(&store, &config, &shared, started + 1);
    assert!(store.topic(root).unwrap().open, "the card stands");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_host_alert_from_before_cards_had_a_detail_stands_and_closes_when_the_worker_registers() {
    use crate::service::hosts::alert_down;
    use crate::store::{NewPost, PostKind};
    let dir = temp_dir("host-card-legacy");
    let shared = Arc::new(Shared::new(1));
    let (config, addr) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock))
        .unwrap()
        .with_routing(config.park_routing());
    let started = shared.workers.started();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    // The alert the build before cards wrote: no detail, no key line.
    let old = store
        .new_post(&NewPost {
            sender: "yardd".to_string(),
            addressee: Some("owner".to_string()),
            kind: PostKind::Alert,
            ticket: None,
            reply_to: None,
            body: "Host lane-host has had no worker for over 300 s (down since 1 ms).".to_string(),
        })
        .unwrap();
    assert_eq!(old.detail, None);
    let alert_ms = config.service.host_alert_secs as i64 * 1000;
    // Still down at the upgrade: the old alert stands and no second is written.
    alert_down(&store, &config, &shared, started + alert_ms);
    assert_eq!(store.open_card("host lane-host").unwrap(), None);
    assert_eq!(
        store
            .open_card_or_legacy(
                "host lane-host",
                Some(&crate::store::cards::host_legacy_prefix("lane-host", false))
            )
            .unwrap(),
        Some(old.id)
    );
    let alerts = store
        .read_posts(&crate::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(alerts.len(), 1, "no duplicate alert");

    let (_stream, reply) = register(&dir, &addr);
    assert!(matches!(reply, Message::Registered { .. }), "{reply:?}");
    wait_until("the worker to register", || {
        shared.workers.get("lane-host").is_some()
    });
    alert_down(&store, &config, &shared, started + alert_ms + 1);
    let topic = store.topic(old.id).unwrap();
    assert!(!topic.open, "the old alert closed");
    assert_eq!(
        topic.replies.last().unwrap().body,
        "Lane-host is reachable again"
    );
    let _ = fs::remove_dir_all(&dir);
}
