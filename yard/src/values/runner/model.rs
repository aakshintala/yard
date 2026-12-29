//! Passive model selection inputs and results.

/// The entry a role pinned a step of a ticket to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ModelPin {
    /// The entry, `<model>[:<effort>]`.
    pub(crate) model: String,
    /// The role that named it.
    pub(crate) by: String,
}

/// The quota readings as a pick reads them. A reading is keyed by its
/// provider, or by `<provider>#<quota_key>` for one limit inside it
/// ([`QuotaView::key`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuotaView {
    /// The providers a job refused on their limit, each with why:
    /// `<provider> depleted until <time>`. Every entry of the provider is
    /// out, whatever its `quota_key` and whatever the feed says since.
    pub(crate) held: std::collections::BTreeMap<String, String>,
    /// The readings that keep an entry out, each with why: the feed's
    /// `depleted`, or `left` under the provider's `min_left`.
    pub(crate) out: std::collections::BTreeMap<String, String>,
    /// The `critical` readings, each with why: they pass for a ticket in
    /// flight and not to launch one ([`QuotaView::launching`]).
    pub(crate) critical: std::collections::BTreeMap<String, String>,
    /// The readings known to have room (`healthy`, `warning` or
    /// `critical`): their entries are tried before those with no reading.
    pub(crate) known: std::collections::BTreeSet<String>,
    /// The pace of each reading that has one, in hundredths (110 is 1.1): a
    /// limit's percent left over the percent of its period still to run,
    /// and for a provider the lowest of its limits'. Read among a list's
    /// equal entries only (models.md, section 3).
    pub(crate) paces: std::collections::BTreeMap<String, i64>,
    /// The entries (`<model>[:<effort>]`) this logical job has already
    /// started on in the pass, each of which failed on a limit: a quota
    /// retry never takes one again, so the retries are bounded by the
    /// list's length whatever the readings say (section 3).
    pub(crate) tried: std::collections::BTreeSet<String>,
    /// The entry the failed job before this one ran on, when that job never
    /// reached a model and this is its one retry: the retry starts on the
    /// same entry, whatever the readings say now (section 3).
    pub(crate) same: Option<String>,
    /// The entries (`<model>[:<effort>]`) of this step stopped on the host
    /// the job runs on, each with why: repeated instant failures stopped
    /// dispatch there until a resume (models.md, amendment 2026-12-11). A
    /// pick passes them over, a retry's `same` too.
    pub(crate) stopped: std::collections::BTreeMap<String, String>,
    /// The entry a role pinned the step to with `yard unpark --model`: the
    /// job runs on it alone, waiting on quota while its provider is out
    /// (models.md, section 3; D-185-1).
    /// Boxed: `JobSpec` holds a `QuotaView`, and `run_job`'s frame sits near
    /// the stack lint.
    pub(crate) pin: Option<Box<ModelPin>>,
    /// The entry whose build job quit with nothing changed: a build pick of
    /// the ticket passes it over unless the pin names it (models.md, section
    /// 3). It is no quota reason, so it opens no quota wait by itself.
    pub(crate) gave_up: Option<String>,
}

impl QuotaView {
    /// What joins a provider and its `quota_key` in a reading's key.
    pub(crate) const KEY_SEP: char = '#';

    /// The key of the reading an entry reads: its provider's, or its
    /// `quota_key`'s inside the provider when it has one.
    pub(crate) fn key(provider: &str, quota_key: Option<&str>) -> String {
        match quota_key {
            Some(quota_key) => format!("{provider}{}{quota_key}", Self::KEY_SEP),
            None => provider.to_string(),
        }
    }

    /// Why quota keeps the entry on `provider` (and `quota_key`) out, or
    /// `None` when it may run.
    pub(crate) fn bar(&self, provider: &str, quota_key: Option<&str>) -> Option<&String> {
        self.held
            .get(provider)
            .or_else(|| self.out.get(&Self::key(provider, quota_key)))
    }

    /// Whether the entry's reading is known to have room.
    pub(crate) fn is_known(&self, provider: &str, quota_key: Option<&str>) -> bool {
        self.known.contains(&Self::key(provider, quota_key))
    }

    /// The pace of the entry's reading, in hundredths, when it has one.
    pub(crate) fn pace(&self, provider: &str, quota_key: Option<&str>) -> Option<i64> {
        self.paces.get(&Self::key(provider, quota_key)).copied()
    }

    /// The view for launching a ticket, or for its first job: a `critical`
    /// reading keeps its entries out too (section 3: finish what is
    /// started before starting more).
    pub(crate) fn launching(mut self) -> QuotaView {
        for (key, why) in std::mem::take(&mut self.critical) {
            self.out.entry(key).or_insert(why);
        }
        self
    }

    /// Whether no reading keeps any entry out.
    pub(crate) fn is_clear(&self) -> bool {
        self.held.is_empty() && self.out.is_empty()
    }

    /// Whether `why`, the reason an entry was passed over, is a dispatch
    /// stop's.
    pub(crate) fn stops(&self, why: &str) -> bool {
        self.stopped.values().any(|stopped| stopped == why)
    }

    /// Why a quota retry passes over `entry`.
    pub(crate) fn tried_why(entry: &str) -> String {
        format!("{entry} hit its limit on this job")
    }

    /// Whether `why`, the reason an entry was passed over, is one quota
    /// gives: its provider is out, or this job already hit its limit on it.
    pub(crate) fn gives(&self, why: &str) -> bool {
        self.held
            .values()
            .chain(self.out.values())
            .any(|out| out == why)
            || self.tried.iter().any(|entry| Self::tried_why(entry) == why)
    }
}

/// The entry a job runs on: the model at its effort, written
/// `<model>:<effort>`, its family, the provider it draws on and, when the
/// runner knows it at the pick, the `[harness.<name>]` that serves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobModel {
    pub(crate) model: String,
    pub(crate) family: String,
    pub(crate) provider: String,
    pub(crate) harness: Option<String>,
}

impl JobModel {
    /// An entry with no provider of its own: `model:<model>`.
    pub fn of(model: &str, family: &str) -> JobModel {
        JobModel {
            model: model.to_string(),
            family: family.to_string(),
            provider: format!("model:{model}"),
            harness: None,
        }
    }
}

/// What a pick over a step's list found: the entry taken, `None` when no
/// entry may run, and each entry passed over before it with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub chosen: Option<JobModel>,
    pub(crate) skipped: Vec<(String, String)>,
    /// The usable equal entries whose paces the pick compared, each with
    /// its pace in hundredths, in list order. Empty when it compared none.
    pub(crate) paces: Vec<(String, i64)>,
    /// The `(model, provider)` of every entry of the list the pick walked,
    /// effort left out, so a later reader knows which list the job used.
    /// Empty from a runner that keeps no list.
    pub(crate) list: Vec<(String, String)>,
    /// The name of every entry of the whole list, past the one chosen too,
    /// that the ticket's `not-harness` marks pass over. A job an earlier
    /// pass left with its inputs written is kept only when its entry is not
    /// one of them.
    pub(crate) marked: Vec<String>,
    /// No entry was chosen, and every entry the host does not refuse the
    /// harness of is passed over by the ticket's `not-harness` marks (or the
    /// host refuses them all): the host can run no harness entry of the
    /// step (`host:<name>:harness`, parks.md section 1). Whether the host
    /// itself refused any is no part of it.
    pub(crate) harness_gap: bool,
}
