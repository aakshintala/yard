//! What the updater on yardd's own host says of a deploy, and yardd's
//! confirmation of its new build (docs/design/worker.md, section 9a). Until
//! the updater's result file says the build is kept, the deploy is
//! unconfirmed ([`Store::unconfirmed_deploy`]) and yardd only answers.
//!
//! Holds: the reader of the result file, and the check each dispatcher tick
//! makes of it.
//!
//! Edit it for: What yardd reads of the updater's result.

use std::path::Path;

use serde::Deserialize;

use crate::ports::job_runner::remote::Workers;
use crate::store::{Deploy, Store, StoreError};

/// Where the updater (`deploy/yard-update.py`) writes the state of the
/// request it last took.
pub const RESULT_FILE: &str = "/var/lib/yard-update/result.json";

/// The part of the updater's result file yardd reads.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct UpdateResult {
    /// The request it answers; `None` when the updater could read none.
    id: Option<String>,
    outcome: String,
}

/// Read the updater's result. A file that is missing, unreadable or half
/// written is an error, and says nothing of the deploy.
fn read(path: &Path) -> Result<UpdateResult, String> {
    let text = std::fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&text).map_err(|error| error.to_string())
}

/// Whether `result` says `deploy`'s build is kept. A result of another
/// deploy, or of a request made before the last one recorded, does not:
/// the file keeps an old answer until the updater takes a new request.
fn keeps(result: &UpdateResult, deploy: &Deploy) -> bool {
    let counter = result
        .id
        .as_deref()
        .and_then(|id| id.strip_prefix(&deploy.name())?.strip_prefix('-'))
        .and_then(|counter| counter.parse::<i64>().ok());
    result.outcome == "installed" && counter.is_some_and(|counter| counter >= deploy.request)
}

/// The deploy that is still not confirmed, by name, once the updater's
/// result at `path` has been read: when it says the build is kept, the
/// deploy is confirmed here and nothing is held any more. With no such
/// deploy the file is not read.
pub fn check(store: &Store, workers: &Workers, path: &Path) -> Result<Option<String>, StoreError> {
    let Some(name) = store.unconfirmed_deploy()? else {
        return Ok(None);
    };
    let Some(deploy) = store.deploy()?.filter(|deploy| deploy.name() == name) else {
        return Ok(None);
    };
    if !read(path).is_ok_and(|result| keeps(&result, &deploy)) {
        return Ok(Some(name));
    }
    // Confirming revokes the tokens whose replacement came into use
    // meanwhile, so the links held on them close with it.
    workers.revoking(|| store.confirm_deploy(deploy.id))?;
    eprintln!("yardd: {name} is confirmed: work goes on");
    store.unconfirmed_deploy()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DeployStep;
    use crate::store::testing::store;

    #[test]
    fn only_an_installed_answer_to_the_deploys_own_request_confirms_it() {
        let (store, _) = store();
        let dir = crate::testing::TempDir::new("deploy", "result");
        let path = dir.join("result.json");
        let workers = Workers::default();
        let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
        store.deploy_request(deploy.id).unwrap();
        store.deploy_step(deploy.id, DeployStep::Yardd).unwrap();
        let request = store.deploy_request(deploy.id).unwrap().unwrap();
        let name = deploy.name();
        assert_eq!(request, format!("{name}-2"));

        let held = Some(name.clone());
        assert_eq!(check(&store, &workers, &path).unwrap(), held, "missing");
        let line = |id: &str, outcome: &str| {
            format!(
                r#"{{"id":{id},"action":"install","commit":"abc123","outcome":"{outcome}","reason":"","running":"abc123","from":1,"to":null}}"#
            )
        };
        let own = format!("\"{request}\"");
        for text in [
            String::new(),
            line(&own, "installed")[..40].to_string(),
            line(&own, "working"),
            line(&own, "answering"),
            line(&own, "restored"),
            line(&own, "refused"),
            line("null", "installed"),
            line(&format!("\"{name}-1\""), "installed"),
            line(&format!("\"{name}0-2\""), "installed"),
            line("\"deploy-999-2\"", "installed"),
        ] {
            std::fs::write(&path, &text).unwrap();
            assert_eq!(check(&store, &workers, &path).unwrap(), held, "{text}");
        }

        std::fs::write(&path, line(&format!("\"{name}-3\""), "installed")).unwrap();
        assert_eq!(check(&store, &workers, &path).unwrap(), None);
        assert!(store.deploy().unwrap().unwrap().confirmed_at.is_some());
    }
}
