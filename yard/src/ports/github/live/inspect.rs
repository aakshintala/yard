//! [`RepoInspect`] over GitHub's REST API.
//! Edit this module when a request behind `yard repo look` changes.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::request::{encode, path_part};
use super::*;
use crate::ports::github::inspect::{AppInstall, FileRead, RepoFacts, RepoFiles, RepoInspect};
use crate::ports::github::reader::reading;

/// Commits, and pull requests, whose checks are counted.
const RECENT: usize = 20;

#[derive(Deserialize)]
struct Commit {
    sha: String,
    commit: CommitDetail,
}

#[derive(Deserialize)]
struct CommitDetail {
    tree: Sha,
}

#[derive(Deserialize)]
struct Sha {
    sha: String,
}

impl LiveGitHub {
    /// A GET with the agents App's installation token.
    fn look(&self, repo: &str, route: &'static str, path: &str) -> Result<Answer, PortError> {
        self.call(App::Agents, repo, "GET", route, path, None)
    }

    /// The newest commits of the default branch, none in an empty repo
    /// (409).
    fn recent_commits(&self, repo: &str, count: usize) -> Result<Vec<Commit>, PortError> {
        let what = format!("list the commits of {repo}");
        let answer = self.look(
            repo,
            "/repos/{owner}/{repo}/commits",
            &format!("/repos/{repo}/commits?per_page={count}"),
        )?;
        if answer.status == 409 {
            return Ok(Vec::new());
        }
        answer.expect_ok(&what)?.json(&what)
    }

    /// What `.github/workflows` holds at `sha`, directories left out.
    fn workflow_dir(&self, repo: &str, sha: &str) -> Result<Vec<String>, PortError> {
        #[derive(Deserialize)]
        struct Entry {
            path: String,
            #[serde(rename = "type")]
            kind: String,
        }
        let what = format!("list the workflows of {repo}");
        let answer = self.look(
            repo,
            "/repos/{owner}/{repo}/contents/{path}",
            &format!("/repos/{repo}/contents/.github/workflows?ref={sha}"),
        )?;
        if answer.status == 404 {
            return Ok(Vec::new());
        }
        let entries: Vec<Entry> = answer.expect_ok(&what)?.json(&what)?;
        Ok((entries.into_iter())
            .filter(|entry| entry.kind != "dir")
            .map(|entry| entry.path)
            .collect())
    }

    /// The names of the check runs and statuses on `sha`.
    fn checks_on(&self, repo: &str, sha: &str) -> Result<BTreeSet<String>, PortError> {
        #[derive(Deserialize)]
        struct Runs {
            check_runs: Vec<Run>,
        }
        #[derive(Deserialize)]
        struct Run {
            name: String,
        }
        #[derive(Deserialize)]
        struct Combined {
            statuses: Vec<Status>,
        }
        #[derive(Deserialize)]
        struct Status {
            context: String,
        }
        let runs = self.every_page(
            repo,
            "/repos/{owner}/{repo}/commits/{ref}/check-runs",
            &format!("/repos/{repo}/commits/{sha}/check-runs"),
            &format!("read the check runs of {repo} at {sha}"),
            |page: Runs| page.check_runs,
        )?;
        let statuses = self.every_page(
            repo,
            "/repos/{owner}/{repo}/commits/{ref}/status",
            &format!("/repos/{repo}/commits/{sha}/status"),
            &format!("read the statuses of {repo} at {sha}"),
            |page: Combined| page.statuses,
        )?;
        Ok((runs.into_iter().map(|run| run.name))
            .chain(statuses.into_iter().map(|status| status.context))
            .collect())
    }
}

/// Whether GitHub reads the file at `path` as a workflow.
fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

impl RepoInspect for LiveGitHub {
    fn app_install(&self, app: App, repo: &str) -> Result<AppInstall, PortError> {
        let _reading = reading("repo_look");
        let what = format!("look up the {} App on {repo}", app.name());
        let answer = self.send_as_app(
            app,
            Some(repo),
            "GET",
            "/repos/{owner}/{repo}/installation",
            &format!("/repos/{repo}/installation"),
            None,
        )?;
        if answer.status != 404 {
            answer.expect_ok(&what)?;
            return Ok(AppInstall {
                installed: true,
                install_url: None,
            });
        }
        #[derive(Deserialize)]
        struct Described {
            html_url: String,
        }
        let what = format!("read the {} App", app.name());
        let described: Described = self
            .send_as_app(app, Some(repo), "GET", "/app", "/app", None)?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(AppInstall {
            installed: false,
            install_url: Some(format!("{}/installations/new", described.html_url)),
        })
    }

    fn repo_facts(&self, repo: &str) -> Result<RepoFacts, PortError> {
        let _reading = reading("repo_look");
        #[derive(Deserialize)]
        struct Repo {
            default_branch: String,
            private: bool,
            archived: bool,
        }
        let what = format!("read {repo}");
        let found: Repo = self
            .look(repo, "/repos/{owner}/{repo}", &format!("/repos/{repo}"))?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(RepoFacts {
            default_branch: found.default_branch,
            private: found.private,
            archived: found.archived,
        })
    }

    fn repo_files(&self, repo: &str) -> Result<RepoFiles, PortError> {
        let _reading = reading("repo_look");
        #[derive(Deserialize)]
        struct Tree {
            tree: Vec<Entry>,
            truncated: bool,
        }
        #[derive(Deserialize)]
        struct Entry {
            path: String,
            #[serde(rename = "type")]
            kind: String,
        }
        let Some(head) = self.recent_commits(repo, 1)?.into_iter().next() else {
            return Ok(RepoFiles::default());
        };
        let what = format!("list the files of {repo}");
        let tree: Tree = self
            .look(
                repo,
                "/repos/{owner}/{repo}/git/trees/{tree_sha}",
                &format!(
                    "/repos/{repo}/git/trees/{}?recursive=1",
                    head.commit.tree.sha
                ),
            )?
            .expect_ok(&what)?
            .json(&what)?;
        let paths: Vec<String> = (tree.tree.into_iter())
            .filter(|entry| entry.kind == "blob")
            .map(|entry| entry.path)
            .collect();
        // A cut tree may have lost workflows: ask for their directory.
        let workflows = if tree.truncated {
            self.workflow_dir(repo, &head.sha)?
        } else {
            paths.clone()
        };
        let workflows = (workflows.into_iter())
            .filter(|path| is_workflow(path))
            .collect();
        Ok(RepoFiles {
            paths,
            workflows,
            truncated: tree.truncated,
        })
    }

    fn check_names(&self, repo: &str) -> Result<Vec<(String, usize)>, PortError> {
        let _reading = reading("repo_look");
        #[derive(Deserialize)]
        struct Pull {
            head: Sha,
        }
        let mut shas: BTreeSet<String> = (self.recent_commits(repo, RECENT)?.into_iter())
            .map(|commit| commit.sha)
            .collect();
        let what = format!("list the pull requests of {repo}");
        let pulls: Vec<Pull> = self
            .look(
                repo,
                "/repos/{owner}/{repo}/pulls",
                &format!("/repos/{repo}/pulls?state=all&per_page={RECENT}"),
            )?
            .expect_ok(&what)?
            .json(&what)?;
        shas.extend(pulls.into_iter().map(|pull| pull.head.sha));
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for sha in &shas {
            for name in self.checks_on(repo, sha)? {
                *seen.entry(name).or_default() += 1;
            }
        }
        Ok(seen.into_iter().collect())
    }

    fn file_text(
        &self,
        repo: &str,
        branch: &str,
        path: &str,
        max_bytes: u64,
    ) -> Result<FileRead, PortError> {
        let _reading = reading("repo_look");
        #[derive(Deserialize)]
        struct File {
            #[serde(rename = "type")]
            kind: String,
            size: u64,
            #[serde(default)]
            content: String,
        }
        let what = format!("read {path} of {repo}");
        let segments: Vec<String> = path.split('/').map(path_part).collect();
        let answer = self.look(
            repo,
            "/repos/{owner}/{repo}/contents/{path}",
            &format!(
                "/repos/{repo}/contents/{}?ref={}",
                segments.join("/"),
                encode(branch)
            ),
        )?;
        if answer.status == 404 {
            return Ok(FileRead::Absent);
        }
        let found: Value = answer.expect_ok(&what)?.json(&what)?;
        // A directory answers with a list.
        if found.is_array() {
            return Ok(FileRead::NotAFile);
        }
        let file: File = serde_json::from_value(found)
            .map_err(|error| failed(format!("{what}: unexpected answer: {error}")))?;
        if file.kind != "file" {
            return Ok(FileRead::NotAFile);
        }
        if file.size > max_bytes {
            return Ok(FileRead::TooLarge);
        }
        // The content is base64 wrapped in lines.
        let encoded: String = file.content.split_whitespace().collect();
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|error| failed(format!("{what}: unexpected answer: {error}")))?;
        Ok(match String::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => FileRead::Text(text),
            _ => FileRead::Binary,
        })
    }
}
