use super::*;

fn outside_world(name: &str) -> World {
    let mut w = World::new(name);
    let mut routing = w.config.park_routing();
    routing.starting.push("surveyor".into());
    routing.budgeted.push("surveyor".into());
    routing.activating.insert(
        "surveyor".into(),
        crate::store::Activating {
            wake_on: vec![],
            max_parallel: 3,
            max_tokens_per_day: Some(10000),
            improve_every_hours: 0,
            always_max_bytes: 8000,
        },
    );
    w.store = w.store.with_routing(routing);
    w
}

const TEXT: &str = "\nAI-written by surveyor.\nA bug with & and # plus café.\n\n";
fn ask(w: &World, repo: &str, target: &[&str], text: &str) -> Result<i64, CliError> {
    w.yard_with_stdin(
        &[
            &[
                "outside",
                "ask",
                "--from",
                "surveyor",
                "--repo",
                repo,
                "--login",
                "posting-owner",
                "--text-file",
                "-",
                "--why",
                "private reasoning",
            ],
            target,
        ]
        .concat(),
        text,
    )
    .map(|out| out.text.parse().unwrap())
}
fn answer(
    w: &World,
    root: i64,
    sender: &str,
    kind: PostKind,
    text: &str,
) -> Result<Post, StoreError> {
    w.store.new_post(&NewPost {
        sender: sender.into(),
        addressee: None,
        kind,
        ticket: None,
        reply_to: Some(root),
        body: text.into(),
    })
}

// Prevents approving a changed draft, losing its bytes, or claiming a public post was sent.
#[test]
fn outside_issue_and_comment_approval_preserve_the_draft_and_prepare_only_manual_posts() {
    let w = outside_world("outside");
    for target in [&["--title", "A & B # café"][..], &["--issue", "42"][..]] {
        let root = ask(&w, "other/project", target, TEXT).unwrap();
        let question = w.store.post(root).unwrap();
        let q = QuestionBody::parse(&question.body).unwrap();
        assert!(q.keep_list);
        assert_eq!(
            q.options
                .iter()
                .map(|o| o.label.as_str())
                .collect::<Vec<_>>(),
            ["Post it", "Don't post"]
        );
        assert_eq!(q.context[1], "Login: posting-owner");
        assert_eq!(q.context[3], format!("Exact text:\n{TEXT}"));
        let changed = question.body.replace("A bug", "A different bug");
        assert!(
            w.yard(&[
                "edit",
                &root.to_string(),
                "--at",
                "1",
                "--by",
                "surveyor",
                "--text",
                &changed
            ])
            .is_err()
        );
        answer(&w, root, OWNER, PostKind::Answer, "A. Post it").unwrap();
        let topic = w.store.topic(root).unwrap();
        let handoffs: Vec<_> = topic
            .replies
            .iter()
            .filter(|p| p.sender == "yardd" && p.kind == PostKind::Post)
            .collect();
        assert_eq!(handoffs.len(), 1);
        let body = &handoffs[0].body;
        assert!(body.starts_with("Nothing has been posted."), "{body}");
        assert!(!body.contains("private reasoning"));
        assert!(
            w.store
                .activations(None, None)
                .unwrap()
                .iter()
                .any(|a| a.role == "surveyor"
                    && a.subject == format!("topic:{root}")
                    && a.state == crate::store::ActivationState::Queued)
        );
        if target[0] == "--title" {
            let url = url::Url::parse(body.lines().last().unwrap()).unwrap();
            assert_eq!(url.path(), "/other/project/issues/new");
            assert_eq!(
                url.query_pairs().collect::<Vec<_>>(),
                [
                    ("title".into(), "A & B # café".into()),
                    ("body".into(), TEXT.into())
                ]
            );
        } else {
            assert!(body.contains("https://github.com/other/project/issues/42"));
            assert!(body.ends_with(TEXT));
        }
        assert!(answer(&w, root, OWNER, PostKind::Answer, "A. Post it").is_err());
        let reopened = Store::open(&w.config.database, w.clock.clone())
            .unwrap()
            .with_routing(w.config.park_routing());
        assert!(
            reopened
                .new_post(&NewPost {
                    sender: OWNER.into(),
                    addressee: None,
                    kind: PostKind::Answer,
                    ticket: None,
                    reply_to: Some(root),
                    body: "A. Post it".into()
                })
                .is_err()
        );
        assert_eq!(
            reopened
                .topic(root)
                .unwrap()
                .replies
                .iter()
                .filter(|p| p.body.starts_with("Nothing has been posted."))
                .count(),
            1
        );
    }
}

#[test]
fn outside_owner_reply_starts_asking_role() {
    let w = outside_world("outside-owner-reply");
    let root = ask(&w, "other/project", &["--issue", "42"], TEXT).unwrap();
    answer(&w, root, OWNER, PostKind::Post, "change the second line").unwrap();
    assert!(w.store.activations(None, None).unwrap().iter().any(|a| a.role == "surveyor" && a.subject == format!("topic:{root}")));
}

// Prevents a loose yes, a declined/closed question or another role's words authorizing work.
#[test]
fn outside_other_answers_never_prepare_a_handoff_or_start_the_asker() {
    let w = outside_world("outside-no");
    for (sender, kind, text) in [
        (OWNER, PostKind::Answer, "B. Don't post"),
        (OWNER, PostKind::Answer, "A. Post it\n\nyes, but change it"),
        (OWNER, PostKind::Post, "yes"),
        ("surveyor", PostKind::Answer, "A. Post it"),
    ] {
        let root = ask(&w, "other/project", &["--issue", "42"], TEXT).unwrap();
        let post = answer(&w, root, sender, kind, text).unwrap();
        assert!(w.store.post_activations(&post).unwrap().is_empty());
        assert!(
            !w.store
                .approves(
                    crate::store::AnswerSubject::Topic(root),
                    crate::store::KeepItem::Credentials
                )
                .unwrap()
        );
        assert!(w.store.activations(None, None).unwrap().is_empty());
        assert!(
            !w.store
                .topic(root)
                .unwrap()
                .replies
                .iter()
                .any(|p| p.body.starts_with("Nothing has been posted."))
        );
    }
    let root = ask(&w, "other/project", &["--issue", "42"], TEXT).unwrap();
    w.store.close_with_note(root, "A. Post it", &[]).unwrap();
    assert!(answer(&w, root, OWNER, PostKind::Answer, "A. Post it").is_err());
    assert!(w.store.activations(None, None).unwrap().is_empty());
    assert!(
        !w.store
            .topic(root)
            .unwrap()
            .replies
            .iter()
            .any(|p| p.body.starts_with("Nothing has been posted."))
    );
}

// Prevents another identity from smuggling a reserved draft or relayed owner approval through post.
#[test]
fn outside_reserved_questions_cannot_bypass_identity_or_draft_checks() {
    let w = outside_world("outside-bypass");
    let root = ask(&w, "other/project", &["--issue", "42"], TEXT).unwrap();
    let body = w.store.post(root).unwrap().body;
    for caller in [
        "admin",
        "owner",
        "lane:t-1",
        "worker:mac",
        "worker:review",
        "flywheel",
    ] {
        assert!(
            w.yard_as(
                caller,
                &[
                    "post", "--from", "surveyor", "--to", "owner", "--kind", "question", "--text",
                    &body
                ]
            )
            .is_err()
        );
    }
    assert!(
        w.yard_as(
            "surveyor",
            &[
                "post",
                "--from",
                "owner",
                "--kind",
                "answer",
                "--reply-to",
                &root.to_string(),
                "--text",
                "A. Post it"
            ]
        )
        .is_err()
    );
    assert!(
        w.yard(&[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--text",
            &body.replace("AI-written", "Written")
        ])
        .is_err()
    );
    w.yard(&[
        "decision",
        "record",
        "--topic",
        &root.to_string(),
        "--owner-said",
        "Post it",
        "--asked",
        "Post this draft?",
        "--covers",
        "this draft",
        "--life",
        "once",
        "--keep-list",
        "credentials",
        "--by",
        "surveyor",
    ])
    .unwrap();
    assert!(
        !w.store
            .approves(
                crate::store::AnswerSubject::Topic(root),
                crate::store::KeepItem::Credentials
            )
            .unwrap()
    );
    assert!(
        !w.store
            .topic(root)
            .unwrap()
            .replies
            .iter()
            .any(|p| p.body.starts_with("Nothing has been posted."))
    );
}

// Prevents leaking private material or routing an internal repo through personal posting.
#[test]
fn outside_refuses_internal_repos_missing_attribution_and_private_data() {
    let mut w = World::new("outside-refused");
    w.store = w
        .store
        .with_redactor(crate::ports::github::redact::Known::new(
            vec!["fixture-secret-value".into()],
            None,
            vec!["fixture-box".into()],
        ));
    let repo = w.config.repos.keys().next().unwrap();
    assert!(ask(&w, repo, &["--issue", "1"], TEXT).is_err());
    assert!(ask(&w, &repo.to_uppercase(), &["--issue", "1"], TEXT).is_err());
    for text in [
        "no attribution",
        "AI-written by someone-else",
        "AI-written by surveyor /home/person/secret",
        "AI-written by surveyor /Users/person/secret",
        "AI-written by surveyor person@example.com",
        "AI-written by surveyor fixture-box",
        "AI-written by surveyor fixture-secret-value",
        "AI-written by surveyor private-box.ts.net",
        "AI-written by surveyor ghp_abcdefghijklmnopqrstuvwxyz1234567890",
    ] {
        assert!(
            ask(&w, "other/project", &["--issue", "1"], text).is_err(),
            "{text}"
        );
    }
    for (repo, target) in [
        ("https://github.com/other/project", &["--issue", "1"][..]),
        ("../project", &["--issue", "1"][..]),
        ("other/project", &["--issue", "0"][..]),
        ("other/project", &["--title", " "][..]),
    ] {
        assert!(ask(&w, repo, target, TEXT).is_err());
    }
}
