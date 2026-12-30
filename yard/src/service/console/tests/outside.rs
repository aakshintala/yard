//! Owner approval through the real console: a reply is never an outside approval.
use super::passkey::{enrolled, request, sign};
use super::*;

#[test]
fn outside_draft_needs_the_signed_unqualified_owner_option_not_a_reply() {
    let (world, phone) = enrolled("outside-owner-approval");
    let cli = crate::cli::Cli::try_parse_from([
        "yard",
        "outside",
        "ask",
        "--from",
        "surveyor",
        "--repo",
        "other/project",
        "--login",
        "posting-owner",
        "--title",
        "Report a bug",
        "--text-file",
        "-",
        "--why",
        "private context",
    ])
    .unwrap();
    let draft = "AI-written by surveyor. Exact bytes & café.\n";
    let out = crate::cli::execute_store(
        &cli.command,
        &world.store,
        &world.config,
        &mut draft.as_bytes(),
    )
    .unwrap();
    let root: i64 = out.text.parse().unwrap();
    let path = format!("/api/questions/{root}/answer");
    let session = Some(phone.session.as_str());
    let plain = request(
        world.addr,
        session,
        "POST",
        &path,
        r#"{"option":"A"}"#,
        None,
    );
    assert_eq!(status(&plain), "401", "{plain}");
    // Even when unsigned session replies normally turn yes/no into answers,
    // an outside draft must wait for the explicit signed option.
    for words in ["yes", "Post it", "yes, but change it"] {
        let body = json!({"text":words}).to_string();
        let reply_path = format!("/api/topics/{root}/reply");
        let reply = request(world.addr, session, "POST", &reply_path, &body, None);
        assert_eq!(status(&reply), "200", "{reply}");
        assert!(world.store.topic(root).unwrap().open);
        assert!(
            !world
                .store
                .topic(root)
                .unwrap()
                .replies
                .iter()
                .any(|p| p.body.starts_with("Nothing has been posted."))
        );
    }
    let body = r#"{"option":"A"}"#;
    let assertion = sign(world.addr, &phone, &path, body);
    let yes = request(world.addr, session, "POST", &path, body, Some(&assertion));
    assert_eq!(status(&yes), "200", "{yes}");
    let topic = world.store.topic(root).unwrap();
    let handoff = topic
        .replies
        .iter()
        .find(|p| p.body.starts_with("Nothing has been posted."))
        .unwrap();
    assert!(!handoff.body.contains("private context"));
    let url = url::Url::parse(handoff.body.lines().last().unwrap()).unwrap();
    assert_eq!(
        url.query_pairs().find(|(key, _)| key == "body").unwrap().1,
        draft
    );
    assert!(world.store.owner_answers("surveyor").unwrap()[0].signed);
}
