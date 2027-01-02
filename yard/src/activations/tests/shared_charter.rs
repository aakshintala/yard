//! Shared charter activation layout and change tracking through the fake runner.
use super::*;
use crate::brief::FIXED_CLOSE;

#[test]
fn members_share_only_the_system_and_restore_and_resume_their_own_state() {
    let mut h = harness(
        "\n[roles.surveyor]\ncharter = {CHARTER}\nmodel = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\nmax_tokens_per_day = 100000000\n",
    );
    let one = h._dir.join("one.md");
    let two = h._dir.join("two.md");
    let common = h._dir.join("shared.md");
    std::fs::write(&one, "first role rules").unwrap();
    std::fs::write(&two, "second role rules").unwrap();
    std::fs::write(&common, "common rules").unwrap();
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut(ROLE)
        .unwrap()
        .charter = Some(one.clone());
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .charter = Some(two.clone());
    h.config.shared_charters.insert(
        "team".into(),
        crate::config::SharedCharter {
            members: vec![ROLE.into(), "surveyor".into()],
            charter: common.clone(),
        },
    );
    let evidence = h
        .store
        .joined(|| {
            let id = h.post("owner", ROLE, PostKind::Post, None);
            h.store.mark_triage(id).map(|()| id)
        })
        .unwrap();
    for (role, text) in [(ROLE, "first lesson"), ("surveyor", "second lesson")] {
        h.store
            .add_lesson(
                &NewLesson {
                    role: role.to_string(),
                    kind: LessonKind::Fact,
                    scopes: vec!["always".into()],
                    evidence: format!("P-{evidence}"),
                    text: text.into(),
                    replaces: None,
                },
                8000,
            )
            .unwrap();
    }
    let [id] = h.tick().try_into().unwrap();
    let first = h.fresh(id);
    let subject = Subject::parse(&h.row(id).subject).unwrap();
    let build_other = || {
        brief_of(
            &h.store,
            &h.config,
            "surveyor",
            &two,
            subject,
            None,
            Default::default(),
            h.store.write_seq().unwrap(),
            false,
        )
        .unwrap()
    };
    let second = build_other();
    let a = h
        .jobs
        .started()
        .into_iter()
        .find(|spec| {
            spec.activation
                .as_ref()
                .is_some_and(|activation| activation.id == id)
        })
        .unwrap()
        .brief;
    let b = second.framed();
    let split = |text: &str| text.find(FIXED_CLOSE).unwrap() + FIXED_CLOSE.len();
    assert_eq!(&a[..split(&a)], &b[..split(&b)]);
    let opening = &a[split(&a)..];
    let role_line = opening
        .find("Role: flywheel; repo: example/widgets")
        .unwrap();
    let part = opening.find("first role rules").unwrap();
    let lesson = opening.find("first lesson").unwrap();
    let subject = opening.find("## Subject").unwrap();
    assert!(role_line < part && part < lesson && lesson < subject);
    assert!(a.contains("### Triage"), "{a}");
    assert!(a.contains("- surveyor: \n"), "{a}");
    assert!(
        a.contains("- flywheel (no daily budget: ask the owner to tag it): first role rules"),
        "{a}"
    );
    assert!(a[split(&a)..].contains("first role rules"));
    assert!(!a.contains("second role rules"));
    assert!(a[split(&a)..].contains("first lesson"));
    assert!(!a.contains("second lesson"));
    assert!(b[split(&b)..].contains("second role rules"));
    assert!(!b.contains("first role rules"));
    assert!(b[split(&b)..].contains("second lesson"));
    assert!(!b.contains("first lesson"));
    assert!(a[..split(&a)].contains("common rules"));
    let held = first.fixed_record();
    std::fs::write(&two, "changed second").unwrap();
    assert_eq!(h.fresh(id).fixed_changes(&held), "");
    std::fs::write(&one, "changed first").unwrap();
    assert!(h.fresh(id).fixed_changes(&held).contains("changed first"));
    let other_held = second.fixed_record();
    std::fs::write(&common, "changed common").unwrap();
    assert!(
        build_other()
            .fixed_changes(&other_held)
            .contains("changed common")
    );
    assert!(h.fresh(id).fixed_changes(&held).contains("changed common"));
    let restored = h.restore(id, "one");
    assert!(restored.contains("changed common"));
    assert!(restored.contains("changed first"));
    assert!(!restored.contains("changed second"));
    assert!(restored.contains("first lesson"));
    assert!(!restored.contains("second lesson"));
}

#[test]
fn shared_members_keep_common_rules_in_single_frame_sessions_and_previews() {
    let mut h = harness("max_tokens_per_day = 100000000\n");
    let charter = h.config.role(ROLE).charter.unwrap();
    let common = h._dir.join("common.md");
    std::fs::write(&common, "## Shared charter\n\nshared test rules").unwrap();
    h.config.shared_charters.insert(
        "team".into(),
        crate::config::SharedCharter {
            members: vec![ROLE.into()],
            charter: common,
        },
    );
    let post = h.post("owner", ROLE, PostKind::Post, None);
    let topic = Subject::of(SubjectKind::Topic, Some(post));
    for (subject, turn) in [
        (Subject::of(SubjectKind::Improve, None), false),
        (topic, true),
    ] {
        let brief = brief_of(
            &h.store,
            &h.config,
            ROLE,
            &charter,
            subject,
            None,
            Default::default(),
            h.store.write_seq().unwrap(),
            turn,
        )
        .unwrap();
        let text = brief.text();
        assert!(
            text.contains("## Shared charter\n\nshared test rules"),
            "{text}"
        );
        assert!(text.contains("Land tickets."), "{text}");
        assert!(brief.cache_bytes.is_none());
    }
    let preview = super::standup::yard(
        &h,
        &[
            "activation",
            "brief",
            "--role",
            ROLE,
            "--subject",
            "improve",
        ],
    );
    assert!(preview.text.contains("shared test rules"));
    assert!(preview.text.contains("Land tickets."));
    assert!(preview.text.contains("Preflight: authenticated gh repos: none (unavailable in this activation); workflows: unavailable in this activation; table discovery: `yard query --schema`."), "{}", preview.text);
    let mut h = harness("max_tokens_per_day = 100000000\n");
    let common = h._dir.join("common.md");
    std::fs::write(&common, "shared test rules").unwrap();
    h.config.shared_charters.insert(
        "team".into(),
        crate::config::SharedCharter {
            members: vec![ROLE.into()],
            charter: common,
        },
    );
    h.config.status.every_hours = 4;
    let ticket = ticket(&h.store, "one", &[]).id;
    h.park(ticket);
    h.tick();
    let status = h
        .rows()
        .into_iter()
        .find(|row| row.subject.starts_with("status:"))
        .unwrap();
    let started = h
        .jobs
        .started()
        .into_iter()
        .find(|spec| spec.activation.as_ref().is_some_and(|a| a.id == status.id))
        .unwrap();
    assert!(started.brief.contains("shared test rules"));
    assert!(started.brief.contains("Land tickets."));
    assert!(!started.brief.contains("Preflight:"), "{}", started.brief);
    assert!(
        !started.brief.contains("yard query --schema"),
        "{}",
        started.brief
    );
    let preview = super::standup::yard(
        &h,
        &[
            "activation",
            "brief",
            "--role",
            ROLE,
            "--subject",
            &status.subject,
        ],
    );
    assert!(preview.text.contains("shared test rules"));
    assert!(preview.text.contains("Land tickets."));
    assert!(!preview.text.contains("Preflight:"), "{}", preview.text);
    assert!(
        !preview.text.contains("yard query --schema"),
        "{}",
        preview.text
    );
}

#[test]
fn shared_rules_reach_improve_and_standup_fake_harness_runs_and_preview() {
    let mut h = super::standup::two("");
    let own = h.config.role(ROLE).charter.unwrap();
    let other = h._dir.join("other.md");
    let common = h._dir.join("shared.md");
    std::fs::write(&other, "other member rules").unwrap();
    std::fs::write(&common, "shared test rules").unwrap();
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .charter = Some(other);
    h.config.shared_charters.insert(
        "team".into(),
        crate::config::SharedCharter {
            members: vec![ROLE.into(), "surveyor".into()],
            charter: common,
        },
    );
    let (_, _, root) = super::standup::opened(&mut h);
    h.jobs.hold(false);
    h.tick();
    h.jobs.hold(true);
    h.tick();
    let improve = h
        .rows()
        .into_iter()
        .find(|row| row.role == ROLE && row.subject == "improve")
        .unwrap();
    let turn = super::standup::turn(&h, ROLE, root.id);
    for id in [improve.id, turn.id] {
        let spec = h
            .jobs
            .started()
            .into_iter()
            .find(|spec| spec.activation.as_ref().is_some_and(|a| a.id == id))
            .unwrap();
        assert!(spec.brief.contains("shared test rules"), "{}", spec.brief);
        assert!(spec.brief.contains("Land tickets."), "{}", spec.brief);
        assert!(!spec.brief.contains("other member rules"), "{}", spec.brief);
        assert!(spec.brief.contains("Preflight: authenticated gh repos: none (unavailable in this activation); workflows: unavailable in this activation; table discovery: `yard query --schema`."), "{}", spec.brief);
    }
    let preview = super::standup::yard(
        &h,
        &[
            "activation",
            "brief",
            "--role",
            ROLE,
            "--subject",
            &turn.subject,
        ],
    );
    assert!(preview.text.contains("shared test rules"));
    assert!(preview.text.contains("Land tickets."));
    assert!(!preview.text.contains("other member rules"));
    assert!(preview.text.contains("Preflight: authenticated gh repos: none (unavailable in this activation); workflows: unavailable in this activation; table discovery: `yard query --schema`."), "{}", preview.text);
    assert!(own.exists());
}

#[test]
fn resumes_send_only_the_changed_members_rules() {
    let mut h = harness(
        "max_tokens_per_day = 100000000\n\n[roles.surveyor]\ncharter = {CHARTER}\nmodel = { model = \"model-a\", effort = \"medium\", family = \"family-a\" }\nmax_tokens_per_day = 100000000\n",
    );
    let own = h.config.role(ROLE).charter.unwrap();
    let other = h._dir.join("other.md");
    let shared = h._dir.join("common.md");
    std::fs::write(&other, "other original").unwrap();
    std::fs::write(&shared, "common original").unwrap();
    h.config
        .roles
        .as_mut()
        .unwrap()
        .get_mut("surveyor")
        .unwrap()
        .charter = Some(other.clone());
    h.config.shared_charters.insert(
        "team".into(),
        crate::config::SharedCharter {
            members: vec![ROLE.into(), "surveyor".into()],
            charter: shared.clone(),
        },
    );
    h.jobs.resumable();
    h.jobs.hold(true);
    let root = h
        .store
        .write_post_fyi(
            &NewPost {
                sender: "surveyor".into(),
                addressee: Some(ROLE.into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "hello".into(),
            },
            &[ROLE.to_string()],
            &[],
            (None, None),
            None,
            None,
            &[],
        )
        .unwrap()
        .id;
    let [mut current] = h.tick().try_into().unwrap();
    for (file, content, expected, absent) in [
        (&other, "other changed", None, "other changed"),
        (&own, "own changed", Some("own changed"), "common original"),
        (
            &shared,
            "common changed",
            Some("common changed"),
            "own changed",
        ),
    ] {
        h.post(ROLE, "", PostKind::Post, Some(root));
        h.jobs.hold(false);
        h.tick();
        assert_eq!(h.row(current).end_reason, Some(EndReason::Waiting));
        std::fs::write(file, content).unwrap();
        h.clock.advance(Duration::from_secs(60));
        h.post("surveyor", "", PostKind::Post, Some(root));
        h.jobs.hold(true);
        [current] = h.tick().try_into().unwrap();
        let resumed = h.jobs.resumed();
        let prompt = &resumed.last().unwrap().1;
        assert!(!prompt.contains(absent), "{prompt}");
        if let Some(expected) = expected {
            assert!(prompt.contains(expected), "{prompt}");
        } else {
            assert!(
                !prompt.contains("The fixed part of your brief changed"),
                "{prompt}"
            );
        }
    }
}
