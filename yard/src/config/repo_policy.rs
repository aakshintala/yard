//! The rules a repo's changes land under (`docs/design/repo-policy.md`): which
//! of their keys load, and what a repo's review asks for.

use super::*;
use crate::conductor::pipeline_load::LoadedConfig;
use crate::values::position::ReviewAsk;

/// What a repo's review asks for: [`Config::review_rule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReviewRule {
    /// The repo asks for no review. A second review for named paths and the
    /// review of a plan still run, by `family`.
    pub(crate) off: bool,
    /// Whether a reviewer must be of another model family than the author.
    pub(crate) family: ReviewFamily,
}

impl ReviewRule {
    /// Which reviews of a head this rule wants and counts.
    pub(crate) fn ask(self) -> ReviewAsk {
        match self.family {
            _ if self.off => ReviewAsk::Off,
            ReviewFamily::Different => ReviewAsk::Different,
            ReviewFamily::PreferDifferent => ReviewAsk::Any,
        }
    }
}

impl Config {
    /// What the review of `repo`'s changes asks for: its own `review`, else
    /// `[models] review_family`, which also says the family of what still
    /// runs under `"off"`.
    pub(crate) fn review_rule(&self, repo: &str) -> ReviewRule {
        let asked = self.repos.get(repo).and_then(|repo| repo.review.as_deref());
        ReviewRule {
            off: asked == Some("off"),
            family: match asked {
                Some("different") => ReviewFamily::Different,
                Some("prefer_different") => ReviewFamily::PreferDifferent,
                _ => self.models.review_family,
            },
        }
    }

    /// Whether the model lists must hold a reviewer outside the authors'
    /// families: the shared setting asks for one, or some repo does.
    pub(crate) fn needs_other_family(&self) -> bool {
        self.models.review_family == ReviewFamily::Different || self.different_repo().is_some()
    }

    fn different_repo(&self) -> Option<&str> {
        self.repos
            .iter()
            .find(|(_, repo)| repo.review.as_deref() == Some("different"))
            .map(|(name, _)| name.as_str())
    }

    /// Refuse model lists that could not carry out a review by another
    /// family where one is asked for, naming both ways on.
    pub(super) fn check_review_families(&self) -> Result<(), String> {
        if !self.needs_other_family() {
            return Ok(());
        }
        let planned = || {
            let faults = self.pipelines.plan_family_refusals(&self.models);
            (faults.is_empty())
                .then_some(())
                .ok_or_else(|| faults.join("\n"))
        };
        self.models
            .check_families()
            .and_then(|()| planned())
            .map_err(|error| {
                let (at, key) = match self.different_repo() {
                    Some(name) if self.models.review_family != ReviewFamily::Different => {
                        (format!("[repos.{name:?}] review"), "review")
                    }
                    _ => ("[models] review_family".to_string(), "review_family"),
                };
                format!(
                    "{error}\n{at} is \"different\": log in to a second model family and list \
                     it, or set {key} = \"prefer_different\""
                )
            })
    }
}

impl Repo {
    pub(crate) fn check_policy(&self) -> Result<(), String> {
        if let Some(review) = &self.review
            && !["different", "prefer_different", "off"].contains(&review.as_str())
        {
            return Err("review must be different, prefer_different or off".into());
        }
        if let Some(approval) = &self.merge_approval {
            if !["none", "owner"].contains(&approval.as_str()) {
                return Err("merge_approval must be none or owner".into());
            }
            if approval == "owner" {
                return Err("merge_approval: this version of yard cannot carry it out yet".into());
            }
        }
        if !self.on {
            return Err("on: this version of yard cannot carry it out yet".into());
        }
        if !self.added_checks.is_empty() && self.ci_verdict.is_some() {
            return Err("added_checks cannot be used with ci_verdict".into());
        }
        let mut names = std::collections::HashSet::new();
        for check in &self.added_checks {
            if check.name.trim().is_empty()
                || !names.insert(&check.name)
                || self.required_checks.contains(&check.name)
            {
                return Err(format!(
                    "added_checks has a blank or duplicate name {:?}",
                    check.name
                ));
            }
        }
        Ok(())
    }
}
