//! `release:<ticket>`: a role told of the first release that holds a ticket's
//! merge (`docs/design/roles.md`, section 2a).
//!
//! Holds: which releases count, the search for the first that contains the
//! merge, when an add is refused, and what the `due` post says.
//!
//! Edit it for: what a `release:` commitment counts, says or refuses.

use std::collections::HashMap;

use crate::ports::github::{GitHub, Release};
use crate::store::{Counts, Store, StoreError, Trigger};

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
    match counts {
        Counts::Nightly => true,
        Counts::Prerelease => !nightly(release),
        Counts::Stable => !nightly(release) && !release.prerelease,
    }
}

/// The tag of the earliest published of `releases` that `counts` and contains
/// `commit`. `compared` holds, by tag, the commit each tag pointed at when it
/// was found not to hold `commit`: it is compared again only once the tag
/// moves. What this call finds is added, so a read that fails part way keeps it.
pub fn first_containing<R: Releases>(
    reads: &R,
    repo: &str,
    mut releases: Vec<Release>,
    counts: Counts,
    commit: &str,
    compared: &mut HashMap<String, String>,
) -> Result<Option<String>, R::Error> {
    releases.sort_by(|a, b| (a.published_at, &a.tag).cmp(&(b.published_at, &b.tag)));
    for release in releases {
        if !counted(&release, counts) || compared.get(&release.tag) == Some(&release.sha) {
            continue;
        }
        if reads.tag_contains(repo, &release.tag, commit)? {
            return Ok(Some(release.tag));
        }
        compared.insert(release.tag, release.sha);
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
    if let Some(commit) = &target.merge
        && let Some(tag) =
            first_containing(reads, repo, releases, counts, commit, &mut HashMap::new())
                .map_err(unread)?
    {
        return Err(refused(format!("{ticket} is already in the release {tag}")));
    }
    Ok(())
}
