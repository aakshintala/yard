//! `yard state rebuild` through the running `yardd`.

use super::*;
use crate::store::testing::execute as sql;

#[test]
fn a_rebuild_mends_one_ticket_or_all_and_clears_an_unreadable_mark() {
    let dir = crate::testing::TempDir::new("state-rebuild", "server");
    let config = slot_host_tests::config(&dir, &["box"], 1);
    let (server, _peers) = slot_host_tests::server(config, &[]);
    let store = Store::open_configured(&server.config.get(), server.clock.clone()).unwrap();
    let ids = ["a", "b"].map(|title| crate::store::testing::ticket(&store, title, &[]).id);
    for id in ids {
        let edited = serde_json::json!({"by": "owner"});
        store.append_event(id, "ticket.edited", &edited).unwrap();
    }
    let ask = |args: &[&str]| {
        let request = Request {
            command: crate::cli::Cli::try_parse_from([&["yard", "state"], args].concat())
                .unwrap()
                .command,
            stdin: String::new(),
            token: None,
        };
        let caller = Caller {
            actor: actor::Actor::Admin,
            token: Presented::None,
        };
        server
            .execute(&request, &caller, None, &mut || false)
            .unwrap()
    };
    let spoil = || {
        sql(
            &store,
            "UPDATE ticket_state SET bad_seq = 1, bad_name = 'x', bad_reason = 'y'",
            [],
        );
    };
    let differing = || {
        let found = ask(&["check"]);
        (found.code, found.value["differs"].as_array().unwrap().len())
    };

    spoil();
    assert_eq!(differing(), (1, 2));
    let one = ask(&["rebuild", &ids[0].to_string()]);
    assert_eq!(one.value["rebuilt"], 1);
    assert_eq!(differing(), (1, 1));
    store.facts(ids[0]).unwrap();

    spoil();
    assert_eq!(ask(&["rebuild", "--all"]).value["rebuilt"], 2);
    assert_eq!(differing(), (0, 0));
}
