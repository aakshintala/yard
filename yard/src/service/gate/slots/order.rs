//! The order builds of one host take its free slots in: each take's place in
//! it, and the first wait among the builds the other rules rank equal.

use super::*;
use crate::service::slot::MARK;
use crate::types::Priority;

/// How long a yardd check's first wait is kept for its retry.
const WAIT_KEPT: Duration = Duration::from_secs(24 * 3600);
/// How long a `yard slot run`'s job keeps its place with no ask (D-1509-1).
const PLACE_KEPT: Duration = Duration::from_secs(300);
/// A run asks again at once while it lives: one not heard for this long is
/// over, and the next run of its job takes its place.
const RUN_GONE: Duration = Duration::from_secs(5);
/// How long past its next expected ask a yardd check keeps its rank
/// (D-1509-1).
const AWAY_PAST: Duration = Duration::from_secs(30);

/// A take's place in the order, kept until its key gets a slot.
pub(super) struct Place {
    /// When it first began to wait, on the slots' clock.
    pub(super) began: Duration,
    /// When it last stopped asking; read only while it is not waiting.
    left: Duration,
    /// Its run said this ask was its last.
    released: bool,
    /// A yardd check whose wait ran out: its need, and until when a slot it
    /// would get stays free for it.
    away: Option<(Need, Duration)>,
}

/// The job of a `yard slot run`'s key; `None` for a yardd check's.
fn job_of(key: &str) -> Option<&str> {
    key.split_once(MARK).map(|(job, _)| job)
}

/// Whether the rules of [`Taken::held`] and [`Taken::fits`] give a slot to
/// `a` before `b`, whichever waited longer.
fn goes_before(a: &Need, b: &Need) -> bool {
    if b.fix {
        return false;
    }
    a.fix
        || (a.first && !b.first && (a.marked || !b.marked))
        || (a.marked && !b.marked && b.level != Priority::Urgent && a.level <= b.level)
}

impl Taken {
    /// `key` starts to wait at `now`: when its wait began. A new run of a
    /// job takes the place of that job's run that is over.
    pub(super) fn arrive(&mut self, key: &str, now: Duration) -> Duration {
        let waiting = &self.waiting;
        self.places.retain(|key, place| {
            let kept = match job_of(key) {
                Some(_) => PLACE_KEPT,
                None => WAIT_KEPT,
            };
            waiting.contains_key(key) || now.saturating_sub(place.left) < kept
        });
        if !self.places.contains_key(key) {
            let before = job_of(key).and_then(|job| {
                self.places
                    .iter()
                    .filter(|(other, place)| self.over(job, other, place, now))
                    .max_by_key(|(_, place)| place.left)
                    .map(|(other, _)| other.clone())
            });
            let began = before
                .and_then(|other| self.places.remove(&other))
                .map_or(now, |place| place.began);
            let place = Place {
                began,
                left: now,
                released: false,
                away: None,
            };
            self.places.insert(key.to_string(), place);
        }
        let Some(place) = self.places.get_mut(key) else {
            return now;
        };
        place.released = false;
        place.away = None;
        place.began
    }

    /// Whether `other` is the place of a run of `job` that is over.
    fn over(&self, job: &str, other: &str, place: &Place, now: Duration) -> bool {
        job_of(other) == Some(job)
            && !self.waiting.contains_key(other)
            && (place.released || now.saturating_sub(place.left) >= RUN_GONE)
    }

    /// `key`'s ask ended at `now` with no slot. A yardd check, which asks
    /// again on its next pass, keeps its rank a while.
    pub(super) fn unserved(&mut self, key: &str, need: &Need, now: Duration) {
        // A key freed while it waited has ended and has no place.
        if let Some(place) = self.places.get_mut(key) {
            place.left = now;
            if need.claim_within.is_none() {
                let until = now + Duration::from_secs(need.retry_secs) + AWAY_PAST;
                place.away = Some((need.clone(), until));
            }
        }
    }

    /// `key` got its slot: its place ends, and so does that of any run of
    /// its job that is over.
    pub(super) fn served(&mut self, key: &str, now: Duration) {
        self.places.remove(key);
        if let Some(job) = job_of(key) {
            let over: Vec<String> = self
                .places
                .iter()
                .filter(|(other, place)| self.over(job, other, place, now))
                .map(|(other, _)| other.clone())
                .collect();
            for other in over {
                self.places.remove(&other);
            }
        }
    }

    /// The run under `key` asks no more.
    pub(super) fn release(&mut self, key: &str) {
        if let Some(place) = self.places.get_mut(key) {
            place.released = true;
        }
    }

    /// Why `key`'s build may not take a free slot now: a rule of
    /// [`Taken::held`], or else the slot is for a build ahead of it that the
    /// host fits: among equals one that began to wait first, or an absent
    /// check of a higher rank.
    pub(super) fn held_in_turn(
        &self,
        cap: u32,
        key: &str,
        need: &Need,
        now: Duration,
    ) -> Option<HeldBack> {
        if let Some(why) = self.held(cap, need) {
            return Some(why);
        }
        let began = self.places.get(key)?.began;
        let mut ahead: Vec<(&Need, Duration)> = self
            .places
            .iter()
            .filter(|(other, _)| other.as_str() != key)
            .filter_map(|(other, place)| {
                let (waits, absent) = match self.waiting.get(other) {
                    Some(waits) => (waits, false),
                    None => match &place.away {
                        Some((waits, until)) if now < *until => (waits, true),
                        _ => return None,
                    },
                };
                // A waiting build of a higher rank is what `held` looks at.
                let first = match goes_before(waits, need) {
                    true => absent,
                    false => !goes_before(need, waits) && place.began < began,
                };
                (first && self.held(cap, waits).is_none()).then_some((waits, place.began))
            })
            .collect();
        ahead.sort_by_key(|(waits, began)| (!waits.fix, !waits.first, *began));
        // Each build ahead that fits beside those before it has a slot kept.
        let mut kept: Vec<&Need> = Vec::new();
        for (waits, _) in ahead {
            if self.fits_beside(cap, waits, &kept).is_none() {
                kept.push(waits);
            }
        }
        let first = kept.first()?;
        // A host that spaces its starts has one next start, not one a slot.
        let spaced = self.gauges.as_ref().is_some_and(Gauges::spaces_starts);
        (spaced || self.fits_beside(cap, need, &kept).is_some()).then_some(HeldBack::Queued {
            ticket: first.ticket,
        })
    }
}
