//! `release:<ticket>`: a role told of the first release that holds a ticket's
//! merge (`docs/design/roles.md`, section 2a).
//!
//! Holds: which releases count, the search for the first that contains the
//! merge, when an add is refused, and what the `due` post says.
//!
//! Edit it for: what a `release:` commitment counts, says or refuses.

use crate::ports::github::{GitHub, Release};
use crate::store::{Counts, Store, StoreError, Trigger};
use crate::types::Timestamp;

/// A release published this long before the merge is not compared with it:
/// it cannot contain the merge. The margin covers clocks that disagree.
const SKEW_MS: i64 = 24 * 60 * 60 * 1000;

/// The reads of GitHub a `release:` wait makes.
pub trait Releases {
    type Error;
    fn releases(&self, repo: &str) -> Result<Vec<Release>, Self::Error>;
    fn tag_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, Self::Error>;
}

/// Read through a GitHub port.
pub struct PortReleases<'a, G: GitHub + ?Sized>(pub &'a G);

impl<G: GitHub + ?Sized> Releases for PortReleases<'_, G> {
    type Error = crate::ports::PortError;

    fn releases(&self, repo: &str) -> Result<Vec<Release>, Self::Error> {
        self.0.releases(repo)
    }

    fn tag_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, Self::Error> {
        self.0.tag_contains(repo, tag, commit)
    }
}

fn nightly(release: &Release) -> bool {
    release.tag.to_ascii_lowercase().contains("nightly")
}

fn counted(release: &Release, counts: Counts) -> bool {
    if nightly(release) {
        counts == Counts::Nightly
    } else {
        !release.prerelease || counts == Counts::Prerelease
    }
}

/// The tag of the earliest published of `releases` that `counts` and contains
/// `commit`, merged at `merged`. A nightly is compared whenever it was
/// published, as its tag moves.
pub fn first_containing<R: Releases>(
    reads: &R,
    repo: &str,
    mut releases: Vec<Release>,
    counts: Counts,
    commit: &str,
    merged: Timestamp,
) -> Result<Option<String>, R::Error> {
    releases.sort_by(|a, b| (a.published_at, &a.tag).cmp(&(b.published_at, &b.tag)));
    for release in releases {
        let too_old = !nightly(&release)
            && release
                .published_at
                .is_some_and(|at| at.0 < merged.0 - SKEW_MS);
        if !too_old
            && counted(&release, counts)
            && reads.tag_contains(repo, &release.tag, commit)?
        {
            return Ok(Some(release.tag));
        }
    }
    Ok(None)
}

/// Refuse an add of a `release:` trigger for a repo with no releases, for a
/// ticket already in one, and when GitHub cannot be read. An unknown ticket
/// is refused by the store's read of it. Any other trigger passes.
pub fn check_release_add<R, E>(store: &Store, trigger: &str, reads: &R) -> Result<(), E>
where
    R: Releases,
    R::Error: std::fmt::Display,
    E: From<StoreError>,
{
    let Ok(Trigger::Released { ticket, counts }) = Trigger::parse(trigger) else {
        return Ok(());
    };
    let refused =
        |why: String| -> E { StoreError::Board(format!("{trigger} is refused: {why}")).into() };
    let target = store.release_target(ticket)?;
    let repo = &target.repo;
    let unread =
        |error: R::Error| refused(format!("the releases of {repo} can't be read: {error}"));
    let releases = reads.releases(repo).map_err(unread)?;
    if releases.is_empty() {
        return Err(refused(format!("{repo} has no releases")));
    }
    if let Some((commit, merged)) = &target.merge
        && let Some(tag) =
            first_containing(reads, repo, releases, counts, commit, *merged).map_err(unread)?
    {
        return Err(refused(format!("{ticket} is already in the release {tag}")));
    }
    Ok(())
}
