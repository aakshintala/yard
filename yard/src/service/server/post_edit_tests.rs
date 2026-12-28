//! Socket edit requests must bind the author and never open client paths.
use super::*;

struct NoLanes;
impl Lanes for NoLanes {
    fn pass(
        &self,
        _: TicketId,
        _: &Shared,
    ) -> Result<crate::conductor::Report, crate::conductor::ConductorError> {
        unreachable!()
    }
    fn main_ci(
        &self,
        _: &str,
    ) -> Result<crate::ports::github::BaseCi, crate::conductor::ConductorError> {
        unreachable!()
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, crate::conductor::ConductorError> {
        unreachable!()
    }
}

fn command(args: &[&str]) -> Command {
    crate::cli::Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args))
        .unwrap()
        .command
}

#[test]
fn an_edit_binds_its_author_even_with_enforcement_off() {
    for enforce in ["off", "warn", "on"] {
        let text = include_str!("../../../yard.example.toml").replacen(
            "enforce = \"off\"",
            &format!("enforce = \"{enforce}\""),
            1,
        );
        let config = crate::config::Config::parse(&text, std::path::Path::new("")).unwrap();
        let server = Server {
            config: config.into(),
            clock: Arc::new(crate::ports::clock::fake::FakeClock::new(
                crate::types::Timestamp(0),
            )),
            lanes: Arc::new(NoLanes),
            shared: Arc::new(Shared::new(1)),
            request_timeout: Duration::from_secs(1),
            response_timeout: Duration::from_secs(1),
        };
        let edit = command(&[
            "edit", "1", "--at", "1", "--by", "surveyor", "--text", "new",
        ]);
        let caller = |name: &str| Caller {
            actor: actor::Actor::Identity(name.into()),
            token: Presented::None,
        };
        assert!(server.admit(&edit, "", &caller("role:surveyor")).is_ok());
        for name in ["role:flywheel", "lane:t-1", "worker:mac"] {
            assert!(
                server.admit(&edit, "", &caller(name)).is_err(),
                "{name}: {enforce}"
            );
        }
        assert!(
            server
                .admit(
                    &edit,
                    "",
                    &Caller {
                        actor: actor::Actor::Admin,
                        token: Presented::None
                    }
                )
                .is_ok()
        );
    }
}

#[test]
fn edits_refuse_reserved_authors_and_local_paths_on_the_socket() {
    for name in ["owner", "admin"] {
        let edit = command(&["edit", "1", "--at", "1", "--by", name, "--text", "new"]);
        assert!(refuse_reserved(&edit).is_err());
    }
    let edit = command(&[
        "edit",
        "1",
        "--at",
        "1",
        "--by",
        "surveyor",
        "--text-file",
        "notes.md",
    ]);
    assert_eq!(names_a_path(&edit), Some("text_file"));
    let page = command(&["page", "check", "page.json"]);
    let config = crate::config::Config::parse(
        include_str!("../../../yard.example.toml"),
        std::path::Path::new(""),
    )
    .unwrap();
    let server = Server {
        config: config.into(),
        clock: Arc::new(crate::ports::clock::fake::FakeClock::new(
            crate::types::Timestamp(0),
        )),
        lanes: Arc::new(NoLanes),
        shared: Arc::new(Shared::new(1)),
        request_timeout: Duration::from_secs(1),
        response_timeout: Duration::from_secs(1),
    };
    let request = Request {
        command: page,
        stdin: "{}".into(),
        token: None,
    };
    let caller = Caller {
        actor: actor::Actor::Admin,
        token: Presented::None,
    };
    let error = server
        .execute(&request, &caller, None, &mut || false)
        .unwrap_err();
    assert!(error.to_string().contains("file names a path"), "{error}");
    let page = command(&["page", "check", "-"]);
    assert_eq!(names_a_path(&page), None);
    let edit = command(&["edit", "1", "--at", "1", "--text-file", "-"]);
    assert_eq!(names_a_path(&edit), None);
}
