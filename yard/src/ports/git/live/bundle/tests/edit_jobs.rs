//! Job-bundle validation uses the same protected bare repo as ticket pushes.
use super::*;
use crate::ports::git::JobPush;

fn push(stand: &Stand, commit: &str, data: String) -> Result<JobPush, PortError> {
    stand.git.push_bundled_job(REPO, 42, || {
        Ok((
            JobPush {
                branch: Some("job/42".into()),
                head: Some(CommitSha(commit.into())),
                diff_stat: "edit".into(),
            },
            Some(data),
        ))
    })
}

fn remote(stand: &Stand) -> String {
    run(
        &stand.dir.join("remote.git"),
        &[
            "for-each-ref",
            "--format=%(objectname)",
            "refs/heads/job/42",
        ],
    )
}

#[test]
fn edit_bundle_lands_once_and_existing_branch_is_never_reused() {
    let stand = Stand::new("edit-lands");
    let head = &stand.commits[1];
    let data = stand.bundle(&[("refs/heads/job/42", head)]);
    push(&stand, head, data.clone()).unwrap();
    assert_eq!(remote(&stand), *head);
    let error = push(&stand, head, data).unwrap_err().to_string();
    assert!(error.contains("already has a branch"), "{error}");
    assert_eq!(remote(&stand), *head);
}

#[test]
fn edit_bundle_refuses_other_names_extra_refs_and_mismatching_commits() {
    for (name, refs) in [
        ("other-name", vec![("refs/heads/main", 1)]),
        (
            "extra-ref",
            vec![("refs/heads/job/42", 1), ("refs/heads/yard/t-1", 0)],
        ),
        ("other-commit", vec![("refs/heads/job/42", 0)]),
    ] {
        let stand = Stand::new(&format!("edit-{name}"));
        let refs: Vec<_> = refs
            .iter()
            .map(|(name, n)| (*name, stand.commits[*n].as_str()))
            .collect();
        let data = stand.bundle(&refs);
        let error = push(&stand, &stand.commits[1], data)
            .unwrap_err()
            .to_string();
        assert!(error.contains("must hold only"), "{error}");
        assert_eq!(remote(&stand), "");
        assert_eq!(
            run(&stand.dir.join("remote.git"), &["rev-parse", "main"]),
            stand.base
        );
    }
}

#[test]
fn edit_bundle_checks_liveness_under_the_repository_lock_and_no_change_pushes_nothing() {
    let stand = Stand::new("edit-fenced");
    let error = stand
        .git
        .push_bundled_job(REPO, 42, || {
            Err(failed("the connection has dropped".into()))
        })
        .unwrap_err();
    assert!(error.to_string().contains("connection has dropped"));
    let result = stand
        .git
        .push_bundled_job(REPO, 42, || {
            Ok((
                JobPush {
                    branch: None,
                    head: None,
                    diff_stat: "no change".into(),
                },
                None,
            ))
        })
        .unwrap();
    assert_eq!(result.head, None);
    assert_eq!(remote(&stand), "");
}
