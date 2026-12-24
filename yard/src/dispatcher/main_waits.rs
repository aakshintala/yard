//! The `main:<owner>/<name>:green:<sha>` commitments: each waited-on main is
//! read once on the PR refresh.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::Dispatcher;
use crate::conductor::settings::Settings;
use crate::ports::github::main_counted;

impl Dispatcher {
    /// Fire the waits whose main has passed since their commit.
    pub(super) fn fire_main_waits(&self) {
        let waits = match self.store.main_waits() {
            Ok(waits) => waits,
            Err(error) => {
                eprintln!("yardd: reading the main commitments: {error}");
                return;
            }
        };
        let mut repos: BTreeMap<String, Vec<(i64, String)>> = BTreeMap::new();
        for (id, repo, sha) in waits {
            repos.entry(repo).or_default().push((id, sha));
        }
        let config = Arc::new(self.config.clone());
        for (repo, waits) in repos {
            let settings = Settings::new(config.clone(), &repo);
            let (main, required) = (settings.main_checks(), settings.required_checks());
            let shas: Vec<&str> = waits.iter().map(|(_, sha)| sha.as_str()).collect();
            let seen = match self
                .lanes
                .main_since(&repo, &shas, main_counted(&main, &required))
            {
                Ok(seen) => seen,
                Err(error) => {
                    eprintln!("yardd: reading main of {repo}: {error}");
                    continue;
                }
            };
            for ((id, _), seen) in waits.iter().zip(seen) {
                if let Some(green) = seen.green
                    && let Err(error) = self.store.fire_main_green(*id, &green)
                {
                    eprintln!("yardd: firing C-{id}: {error}");
                }
            }
        }
    }
}
