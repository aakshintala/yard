//! Service transport regressions: a stolen helper grant cannot free a slot
//! off-route, while its guard can clean up on its attested route after exit.
use super::*;
use crate::StoreConfig;
use crate::ports::job_runner::remote::Connection;
use crate::types::Timestamp;
use crate::worker::protocol::{RelayCommand, RelayRoute};
use std::net::{TcpListener, TcpStream};

mod placed;

const TOKEN: &str = "yard_helper_relay_transport_test";

struct World {
    _dir: crate::testing::TempDir,
    server: Server,
    store: Store,
    route: RelayRoute,
}

fn world(helper: bool) -> World {
    let dir = crate::testing::TempDir::new("relay", "service");
    let mut config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    config.identity.enforce = Enforce::On;
    let role = config.roles.as_mut().unwrap().get_mut("flywheel").unwrap();
    role.account = Some("yard-role-flywheel".into());
    role.runner = Some("/run/yard-role-flywheel/runner.sock".into());
    let mut server = crate::service::server::tests::quiet_server();
    server.config = config.clone().into();
    let store = Store::open_configured(&config, server.clock.clone()).unwrap();
    let activation = crate::store::testing::running_activation(&store, "flywheel");
    crate::store::testing::execute(
        &store,
        "INSERT INTO activation_placements (activation, host, generation) VALUES (?1, ?2, 1)",
        rusqlite::params![activation, config.service.host],
    );
    store
        .bind_role_route(
            &store.activation(activation).unwrap(),
            &config
                .role_mapping("flywheel", &config.service.host)
                .unwrap(),
            &config.service.host,
        )
        .unwrap();
    let saved = store.role_route(activation).unwrap().unwrap();
    let mut route = RelayRoute {
        role: "flywheel".into(),
        activation,
        key: saved.key,
        host: saved.placement.host,
        generation: saved.placement.generation,
        uid: 12001,
        account: saved.account.unwrap(),
        runner: saved.runner.unwrap(),
        mapping_revision: saved.mapping_revision,
    };
    let store = store.with_activation(activation, "flywheel");
    if helper {
        let job = store.new_helper("model-a").unwrap();
        store
            .place_helper(job.id, "example/widgets", &route.host)
            .unwrap();
        route.key = job.key;
    }
    store
        .issue_relay_token(
            config.identity.enforce == crate::config::Enforce::On,
            &config.role_mapping(&route.role, &route.host).unwrap(),
            &route,
            &actor::hash(TOKEN),
            Timestamp(i64::MAX),
        )
        .unwrap();
    World {
        _dir: dir,
        server,
        store,
        route,
    }
}

fn connection(host: &str) -> (Arc<Connection>, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (stream, _) = listener.accept().unwrap();
    (Arc::new(Connection::new(host, stream)), client)
}

fn command(route: &RelayRoute, command: Command) -> RelayCommand {
    RelayCommand {
        route: route.clone(),
        peer_uid: route.uid,
        request: serde_json::to_string(&Request {
            command,
            stdin: String::new(),
            token: Some(TOKEN.into()),
        })
        .unwrap(),
    }
}

fn status() -> Command {
    Command::Status(crate::cli::StatusArgs {
        role: None,
        doing: None,
        waiting: Vec::new(),
        note: None,
        by: None,
        history: false,
    })
}

fn answer(world: &World, link: &Arc<Connection>, command: &RelayCommand) -> Response {
    serde_json::from_str(
        &world
            .server
            .answer_relay(&world.route.host, link, command)
            .0,
    )
    .unwrap()
}

#[test]
fn only_the_registered_live_link_can_execute_a_relay_command() {
    let world = world(false);
    let (registered, _peer) = connection(&world.route.host);
    let (stale, _old_peer) = connection(&world.route.host);
    assert!(world.server.shared.workers.insert(registered.clone()));
    let request = command(&world.route, status());
    assert!(matches!(
        answer(&world, &registered, &request),
        Response::Ok(_)
    ));
    assert!(
        matches!(answer(&world, &stale, &request), Response::Error(e) if e.to_string() == "unauthorized")
    );
    registered.close();
    assert!(matches!(
        answer(&world, &registered, &request),
        Response::Error(_)
    ));
}

#[test]
fn a_role_sessions_attested_route_takes_a_build_slot_on_its_host() {
    let world = world(false);
    // The world's improve activation may run no build (roles.md section 4).
    crate::store::testing::execute(
        &world.store,
        "UPDATE activations SET subject_kind = 'due', subject_id = '1'",
        [],
    );
    let (link, _peer) = connection(&world.route.host);
    assert!(world.server.shared.workers.insert(link.clone()));
    let slots = world.server.shared.slots(&world.route.host);
    slots.set_cap(1);
    let take = Command::Build(BuildCommand::Slot {
        command: SlotCommand::Take {
            job: world.route.key.clone(),
            wait_ms: Some(0),
            run: None,
        },
    });
    let answered = answer(&world, &link, &command(&world.route, take));
    assert!(
        matches!(&answered, Response::Ok(out) if out.value["slot"] == 1),
        "{answered:?}"
    );
    assert_eq!(slots.in_use(), 1);

    let Response::Ok(taken) = answered else {
        unreachable!()
    };
    let key = taken.value["key"].as_str().unwrap().to_string();
    let claim = Command::Build(BuildCommand::Slot {
        command: SlotCommand::Claim {
            key: key.clone(),
            pid: None,
        },
    });
    for request in [claim, free(&key)] {
        let answered = answer(&world, &link, &command(&world.route, request));
        assert!(matches!(answered, Response::Ok(_)), "{answered:?}");
    }
    assert_eq!(slots.in_use(), 0);
}

fn hold(world: &World) -> String {
    let key = format!("{}.slot.test", world.route.key);
    let slots = world.server.shared.slots(&world.route.host);
    slots.set_cap(1);
    slots
        .take(
            &key,
            Duration::ZERO,
            &crate::service::gate::Need {
                repo: "example/widgets".into(),
                ..Default::default()
            },
        )
        .unwrap();
    key
}

fn free(key: &str) -> Command {
    Command::Build(BuildCommand::Slot {
        command: SlotCommand::Free {
            key: key.into(),
            peak_mem_mb: None,
        },
    })
}

fn held(world: &World, key: &str) -> bool {
    world.server.shared.slots(&world.route.host).holds(key)
}

#[test]
fn direct_socket_and_bearer_never_release_a_relay_helpers_slot() {
    for retired in [false, true] {
        let mut world = world(true);
        let key = hold(&world);
        if retired {
            world.store.stop_activation(world.route.activation).unwrap();
        }
        for enforce in [Enforce::On, Enforce::Off, Enforce::Warn] {
            let mut config = (*world.server.config.get()).clone();
            config.identity.enforce = enforce;
            world.server.config = config.into();
            let request = Request {
                command: free(&key),
                stdin: String::new(),
                token: Some(TOKEN.into()),
            };
            assert!(matches!(
                world
                    .server
                    .respond_named(&request, world.route.uid, &mut || false)
                    .0,
                Response::Error(_)
            ));
            assert!(held(&world, &key));
            assert!(
                !world
                    .server
                    .answer_bearer(&request, TOKEN, "elsewhere", &mut || false)
                    .0
            );
            assert!(held(&world, &key));
        }
    }
}

#[test]
fn retired_helpers_release_only_their_own_slot_on_the_attested_route() {
    for ended in [false, true] {
        let world = world(true);
        let key = hold(&world);
        if ended {
            let helper = world
                .store
                .helpers(world.route.activation, false)
                .unwrap()
                .into_iter()
                .find(|h| h.key == world.route.key)
                .unwrap();
            world
                .store
                .finish_helper(
                    helper.id,
                    crate::ports::job_runner::JobState::Succeeded,
                    "",
                    (None, &Default::default()),
                    None,
                )
                .unwrap();
        } else {
            world.store.stop_activation(world.route.activation).unwrap();
        }
        let (link, _peer) = connection(&world.route.host);
        assert!(world.server.shared.workers.insert(link.clone()));
        let read = command(
            &world.route,
            Command::Ticket {
                command: TicketCommand::Ready,
            },
        );
        assert!(matches!(answer(&world, &link, &read), Response::Error(_)));
        let mut request = command(&world.route, free(&key));
        request.peer_uid += 1;
        assert!(matches!(
            answer(&world, &link, &request),
            Response::Error(_)
        ));
        assert!(held(&world, &key));
        request.peer_uid = world.route.uid;
        let (stale, _old_peer) = connection(&world.route.host);
        assert!(matches!(
            answer(&world, &stale, &request),
            Response::Error(_)
        ));
        assert!(held(&world, &key));
        let other = command(&world.route, free("another-helper.slot.test"));
        assert!(matches!(answer(&world, &link, &other), Response::Error(_)));
        assert!(held(&world, &key));
        assert!(matches!(answer(&world, &link, &request), Response::Ok(_)));
        assert!(!held(&world, &key));
    }
}
