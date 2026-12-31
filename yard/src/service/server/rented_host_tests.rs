//! Rented-host commands must not be reachable through activation tokens over TCP.

use super::*;

#[test]
fn rented_host_commands_refuse_even_the_chief_over_the_network() {
    let server = tests::quiet_server();
    for args in [
        vec!["yard", "host", "rent", "rental"],
        vec!["yard", "host", "sleep", "rental"],
        vec!["yard", "host", "sleep", "rental", "--now"],
        vec!["yard", "host", "delete", "rental"],
        vec!["yard", "host", "list"],
    ] {
        let request = Request {
            command: crate::cli::Cli::try_parse_from(args.clone())
                .unwrap()
                .command,
            stdin: String::new(),
            token: None,
        };
        let caller = Caller {
            actor: actor::Actor::Identity("role:chief".into()),
            token: Presented::None,
        };
        let response =
            server.respond_as(&request, Ok(caller), Some("10.0.0.5:1234"), &mut || false);
        match response {
            Response::Error(error) => assert!(
                error
                    .to_string()
                    .contains("rented host commands are refused over the network"),
                "{args:?}: {error}"
            ),
            other => panic!("{args:?}: {other:?}"),
        }
    }
}
