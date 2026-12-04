//! A lane's `gh-token` reads its repo and cannot push to it (worker.md W6).
//! GitHub does the refusing, so this runs against GitHub: set
//! `YARD_TEST_LANE_GH_TOKEN` to a token `yard gh-token --repo <repo>` gave a
//! lane's `YARD_TOKEN`, and `YARD_TEST_GH_REPO` to that scratch `owner/name`.
//! Without both it says so and passes. That the token asks GitHub for
//! `contents` read alone is tested without GitHub in `service::authz` and
//! `service::server`.

use std::process::Command;

fn git(args: &[&str]) -> std::process::Output {
    Command::new("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .output()
        .unwrap()
}

#[test]
fn a_lane_token_fetches_its_repo_and_github_refuses_its_push() {
    let (Ok(token), Ok(repo)) = (
        std::env::var("YARD_TEST_LANE_GH_TOKEN"),
        std::env::var("YARD_TEST_GH_REPO"),
    ) else {
        eprintln!("skipped: set YARD_TEST_LANE_GH_TOKEN and YARD_TEST_GH_REPO");
        return;
    };
    let url = format!("https://x-access-token:{token}@github.com/{repo}.git");
    // The token is good: it reads the repo.
    let listed = git(&["ls-remote", &url, "HEAD"]);
    assert!(listed.status.success(), "the lane token cannot read {repo}");
    let head = String::from_utf8_lossy(&listed.stdout);
    let head = head.split_whitespace().next().unwrap().to_string();

    // A push of the head it read to a new branch is refused.
    let dir = std::env::temp_dir().join(format!("yard-lane-token-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let dir_text = dir.to_str().unwrap();
    assert!(git(&["init", "--quiet", dir_text]).status.success());
    assert!(
        git(&["-C", dir_text, "fetch", "--quiet", &url, &head])
            .status
            .success()
    );
    let refspec = format!("{head}:refs/heads/yard-lane-token-test");
    let pushed = git(&["-C", dir_text, "push", &url, &refspec]);
    let _ = std::fs::remove_dir_all(&dir);
    let stderr = String::from_utf8_lossy(&pushed.stderr).replace(&token, "<token>");
    assert!(!pushed.status.success(), "the push went through: {stderr}");
    assert!(
        stderr.contains("403") || stderr.contains("denied") || stderr.contains("not allowed"),
        "refused for another reason: {stderr}"
    );
}
