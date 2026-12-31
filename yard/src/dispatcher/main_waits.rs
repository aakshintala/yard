//! The `main:<owner>/<name>:green:<sha>` commitments and merge holds: each
//! waited-on main is read once on the PR refresh.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::Dispatcher;
use crate::conductor::settings::Settings;
use crate::ports::github::main_counted;
use crate::store::{StoreError, Trigger};

impl Dispatcher {
    /// Fire the waits whose main has passed since their commit.
    pub(super) fn fire_main_waits(&self) {
        let waits = match self.waits_on_main() {
            Ok(waits) => waits,
            Err(error) => {
                eprintln!("yardd: reading the main commitments: {error}");
                return;
            }
        };
        let mut repos: BTreeMap<String, Vec<(Option<i64>, String)>> = BTreeMap::new();
        for (id, repo, sha) in waits {
            repos.entry(repo).or_default().push((id, sha));
        }
        let config = Arc::new(self.config.clone());
        for (repo, waits) in repos {
            if self
                .config
                .repos
                .get(&repo)
                .is_some_and(|settings| settings.access_only)
            {
                continue;
            }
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
            for ((id, sha), seen) in waits.iter().zip(seen) {
                let Some(green) = seen.green else {
                    continue;
                };
                let fired = match id {
                    Some(id) => self.store.fire_main_green(*id, &green),
                    None => self.store.meet_merge_holds(&Trigger::MainGreen {
                        repo: repo.clone(),
                        sha: sha.clone(),
                    }),
                };
                if let Err(error) = fired {
                    eprintln!("yardd: firing on main of {repo}: {error}");
                }
            }
        }
    }

    /// What waits on a main, as (commitment, repo, sha); no commitment is a
    /// merge hold.
    fn waits_on_main(&self) -> Result<Vec<(Option<i64>, String, String)>, StoreError> {
        let mut waits: Vec<_> = self
            .store
            .main_waits()?
            .into_iter()
            .map(|(id, repo, sha)| (Some(id), repo, sha))
            .collect();
        for trigger in self.store.merge_hold_waits()? {
            if let Trigger::MainGreen { repo, sha } = trigger {
                waits.push((None, repo, sha));
            }
        }
        Ok(waits)
    }
}
