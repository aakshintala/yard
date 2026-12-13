//! Role marks and the owner's last look at each thread
//! (`docs/design/console-api.md`, Amendment 2026-12-05 (5), ticket 29).
//!
//! A mark is one glyph and one colour from `console/marks.json`, the file
//! the page reads too. A role that picked none has the pair its name gives:
//! a stable hash over the 192 pairs of the file's first 24 glyphs and first
//! 8 colours, so it is the same in every run and release, and a glyph or
//! colour added at the end of the file changes no derived mark. No two
//! roles hold the same pair.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Store, StoreError};

/// The set the console ships, embedded.
pub const MARKS_JSON: &str = include_str!("../../console/marks.json");

#[derive(Debug, Clone, Deserialize)]
pub struct Glyph {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Colour {
    pub name: String,
    pub light: String,
    pub dark: String,
}

/// The glyphs and colours a role may pick, and the fixed glyphs of the
/// owner and `yardd`, which no role may.
#[derive(Debug, Clone, Deserialize)]
pub struct MarkSet {
    pub glyphs: Vec<Glyph>,
    pub colours: Vec<Colour>,
    pub fixed: Vec<Glyph>,
}

/// The embedded set. The file is checked by a test, so a bad one never
/// ships.
#[allow(clippy::expect_used)] // the file is compiled in and parsed by a test
pub fn mark_set() -> &'static MarkSet {
    static SET: OnceLock<MarkSet> = OnceLock::new();
    SET.get_or_init(|| serde_json::from_str(MARKS_JSON).expect("console/marks.json parses"))
}

/// A role's mark: a glyph name and a colour name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Mark {
    pub glyph: String,
    pub colour: String,
}

/// A role's mark and whether the role picked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RoleMark {
    pub mark: Mark,
    pub picked: bool,
}

/// The glyphs and colours, from the start of the file, that derived marks
/// range over. A name added to the file lands after them, so it can be
/// picked but never derived, and the derived marks of existing roles stay.
const DERIVED_GLYPHS: usize = 24;
const DERIVED_COLOURS: usize = 8;
const DERIVED_PAIRS: usize = DERIVED_GLYPHS * DERIVED_COLOURS;

impl MarkSet {
    /// The pair at `index` in the file's order: glyph by glyph, each with
    /// every colour in turn, over the first [`DERIVED_PAIRS`].
    fn pair(&self, index: usize) -> Mark {
        Mark {
            glyph: self.glyphs[index / DERIVED_COLOURS].name.clone(),
            colour: self.colours[index % DERIVED_COLOURS].name.clone(),
        }
    }

    /// Where `mark` stands among the derived pairs; `None` for a pair that
    /// uses a name added later.
    fn index(&self, mark: &Mark) -> Option<usize> {
        let glyph = self.glyphs.iter().position(|g| g.name == mark.glyph)?;
        let colour = self.colours.iter().position(|c| c.name == mark.colour)?;
        (glyph < DERIVED_GLYPHS && colour < DERIVED_COLOURS)
            .then_some(glyph * DERIVED_COLOURS + colour)
    }

    /// The index of the pair `name` gives: FNV-1a over its bytes, which no
    /// release changes.
    fn derived_index(&self, name: &str) -> usize {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in name.bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        (hash % DERIVED_PAIRS as u64) as usize
    }

    /// The text `yard role mark --list` prints: the glyphs, then the
    /// colours, one name to a line under each heading.
    pub fn listing(&self) -> String {
        let mut out = String::from("glyphs:\n");
        for glyph in &self.glyphs {
            out.push_str(&format!("  {}\n", glyph.name));
        }
        out.push_str("colours:\n");
        for colour in &self.colours {
            out.push_str(&format!("  {}\n", colour.name));
        }
        out.trim_end().to_string()
    }
}

/// Every role's mark: each picked pair, then for each of `roles` with no
/// pick, in byte order of its name, the pair its name gives, or when a role
/// holds that one the next pair in the file's order that none holds.
/// Refused when a role finds no pair free: no two roles share a mark.
pub fn resolve(
    roles: &[&str],
    picked: &BTreeMap<String, Mark>,
) -> Result<BTreeMap<String, RoleMark>, StoreError> {
    resolve_in(mark_set(), roles, picked)
}

fn resolve_in(
    set: &MarkSet,
    roles: &[&str],
    picked: &BTreeMap<String, Mark>,
) -> Result<BTreeMap<String, RoleMark>, StoreError> {
    let mut held: BTreeSet<usize> = picked.values().filter_map(|mark| set.index(mark)).collect();
    let mut marks: BTreeMap<String, RoleMark> = picked
        .iter()
        .filter(|(role, _)| roles.contains(&role.as_str()))
        .map(|(role, mark)| {
            (
                role.clone(),
                RoleMark {
                    mark: mark.clone(),
                    picked: true,
                },
            )
        })
        .collect();
    let mut unpicked: Vec<&str> = roles
        .iter()
        .copied()
        .filter(|role| !picked.contains_key(*role))
        .collect();
    unpicked.sort_unstable();
    unpicked.dedup();
    for role in unpicked {
        let start = set.derived_index(role);
        // The probe visits each pair once; none free means every pair is
        // held, and a role may not share one.
        let index = (0..DERIVED_PAIRS)
            .map(|step| (start + step) % DERIVED_PAIRS)
            .find(|candidate| !held.contains(candidate))
            .ok_or_else(|| {
                StoreError::Board(format!(
                    "{role} has no free mark: all {DERIVED_PAIRS} pairs are held, \
                     so there are more roles than marks"
                ))
            })?;
        held.insert(index);
        marks.insert(
            role.to_string(),
            RoleMark {
                mark: set.pair(index),
                picked: false,
            },
        );
    }
    Ok(marks)
}

/// What `yard role mark` changed: the role, its mark before and after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarkChange {
    pub role: String,
    pub old: Mark,
    pub new: Mark,
}

/// The audit action a mark change writes.
pub const MARK_CHANGED: &str = "role.mark_changed";

impl Store {
    /// The pairs roles picked.
    pub fn picked_marks(&self) -> Result<BTreeMap<String, Mark>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT role, glyph, colour FROM role_marks")?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                Mark {
                    glyph: row.get(1)?,
                    colour: row.get(2)?,
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The mark of each of `roles`.
    pub fn marks(&self, roles: &[&str]) -> Result<BTreeMap<String, RoleMark>, StoreError> {
        resolve(roles, &self.picked_marks()?)
    }

    /// Set `role`'s mark, as `by`: the glyph and colour given, the one not
    /// given kept as the role's mark has it now. The whole pair is stored as
    /// picked. Refused for a name the set does not hold, a role not in
    /// `roles`, and a pair another role holds, naming that role. Writes
    /// `role.mark_changed` to the audit.
    pub fn set_mark(
        &self,
        roles: &[&str],
        role: &str,
        glyph: Option<&str>,
        colour: Option<&str>,
        by: &str,
    ) -> Result<MarkChange, StoreError> {
        let set = mark_set();
        if !roles.contains(&role) {
            return Err(StoreError::Board(format!(
                "{role} is not a configured role"
            )));
        }
        if let Some(glyph) = glyph
            && !set.glyphs.iter().any(|g| g.name == glyph)
        {
            return Err(StoreError::Board(format!(
                "{glyph} is not a glyph in the set: `yard role mark --list` prints them"
            )));
        }
        if let Some(colour) = colour
            && !set.colours.iter().any(|c| c.name == colour)
        {
            return Err(StoreError::Board(format!(
                "{colour} is not a colour in the set: `yard role mark --list` prints them"
            )));
        }
        let tx = self.transaction()?;
        let marks = self.marks(roles)?;
        let old = marks[role].mark.clone();
        let new = Mark {
            glyph: glyph.unwrap_or(&old.glyph).to_string(),
            colour: colour.unwrap_or(&old.colour).to_string(),
        };
        let picked = self.picked_marks()?;
        let holder = marks
            .iter()
            .map(|(name, held)| (name.as_str(), &held.mark))
            .chain(picked.iter().map(|(name, mark)| (name.as_str(), mark)))
            .find(|(name, mark)| *name != role && **mark == new);
        if let Some((holder, _)) = holder {
            return Err(StoreError::Board(format!(
                "{} {} is {holder}'s mark",
                new.colour, new.glyph
            )));
        }
        let at = self.now();
        self.conn.execute(
            "INSERT INTO role_marks (role, glyph, colour, at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (role) DO UPDATE SET glyph = ?2, colour = ?3, at = ?4",
            params![role, new.glyph, new.colour, at.0],
        )?;
        let change = MarkChange {
            role: role.to_string(),
            old,
            new,
        };
        self.conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![
                by,
                MARK_CHANGED,
                json!({ "role": change.role, "old": change.old, "new": change.new }).to_string(),
                at.0
            ],
        )?;
        tx.commit()?;
        Ok(change)
    }

    /// Record that the owner has seen topic `topic` up to post `post`, now.
    /// The post only moves forward: a lower id keeps the higher. The time
    /// moves forward on every call, so opening a thread clears a reaction's
    /// unread mark with no new post (console-api.md Amendment 22, D-448-1).
    pub fn mark_read(&self, topic: i64, post: i64) -> Result<(), StoreError> {
        let at = self.now();
        self.conn.execute(
            "INSERT INTO reads (topic, post, at) VALUES (?1, ?2, ?3)
             ON CONFLICT (topic) DO UPDATE SET post = MAX(reads.post, excluded.post),
                                               at = MAX(reads.at, excluded.at)",
            params![topic, post, at.0],
        )?;
        Ok(())
    }

    /// The newest post the owner has seen in topic `topic` and when the
    /// owner last looked, `None` when never.
    pub fn read_of(&self, topic: i64) -> Result<Option<(i64, i64)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT post, at FROM reads WHERE topic = ?1",
                [topic],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// The newest post the owner has seen in each topic that has a row.
    pub fn reads(&self) -> Result<BTreeMap<i64, i64>, StoreError> {
        let mut statement = self.conn.prepare("SELECT topic, post FROM reads")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    const ROLES: [&str; 3] = ["flywheel", "surveyor", "switchyard"];

    fn is_word(name: &str) -> bool {
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase())
    }

    #[test]
    fn the_set_has_24_glyphs_and_8_colours_each_named_once_with_owner_and_yard_fixed() {
        let set = mark_set();
        assert_eq!(
            (set.glyphs.len(), set.colours.len(), DERIVED_PAIRS),
            (24, 8, 192)
        );
        let mut names: Vec<&str> = set
            .glyphs
            .iter()
            .chain(&set.fixed)
            .map(|g| g.name.as_str())
            .collect();
        names.extend(set.colours.iter().map(|c| c.name.as_str()));
        assert!(names.iter().all(|name| is_word(name)), "{names:?}");
        let unique: BTreeSet<&str> = names.iter().copied().collect();
        assert_eq!(unique.len(), names.len(), "a name is used twice");
        let fixed: Vec<&str> = set.fixed.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(fixed, ["owner", "yard"]);
        for colour in &set.colours {
            for value in [&colour.light, &colour.dark] {
                assert!(value.len() == 7 && value.starts_with('#'), "{value}");
            }
        }
    }

    /// No colour is yellow or near it: its hue is outside 30 to 75 degrees
    /// in both values, where amber, orange-yellow and yellow sit.
    #[test]
    fn no_colour_is_yellow_or_close_to_it() {
        fn hue(hex: &str) -> f64 {
            let channel = |i: usize| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
            let (r, g, b) = (channel(1) / 255.0, channel(3) / 255.0, channel(5) / 255.0);
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let d = max - min;
            if d == 0.0 {
                return -1.0;
            }
            let h = if max == r {
                ((g - b) / d).rem_euclid(6.0)
            } else if max == g {
                (b - r) / d + 2.0
            } else {
                (r - g) / d + 4.0
            };
            h * 60.0
        }
        for colour in &mark_set().colours {
            for value in [&colour.light, &colour.dark] {
                let h = hue(value);
                assert!(
                    !(30.0..=75.0).contains(&h),
                    "{} {value} has hue {h}",
                    colour.name
                );
            }
        }
    }

    #[test]
    fn a_role_with_no_pick_reads_the_same_derived_mark_every_time() {
        let (store, _) = store();
        let first = store.marks(&ROLES).unwrap();
        let again = store.marks(&ROLES).unwrap();
        assert_eq!(first, again);
        assert!(first.values().all(|mark| !mark.picked));
        // The pair is a fixed function of the name. These are written out,
        // not computed by the code under test, so a change to the hash, the
        // glyph or colour order, or a name's removal changes the mark of every
        // role that picked none, and fails here (Amendment D-278-1 (4)).
        let pinned = |role: &str| {
            let mark = &resolve(&[role], &BTreeMap::new()).unwrap()[role].mark;
            (mark.glyph.clone(), mark.colour.clone())
        };
        for (role, glyph, colour) in [
            ("flywheel", "crown", "rose"),
            ("surveyor", "key", "green"),
            ("switchyard", "pill", "teal"),
            ("coordinator", "flag", "rose"),
            ("design", "arrow", "slate"),
            ("a", "drop", "blue"),
            ("scout", "circle", "teal"),
        ] {
            assert_eq!(
                pinned(role),
                (glyph.to_string(), colour.to_string()),
                "{role}"
            );
        }
        // The store reads the same pairs (no collision among these three).
        let from_store: Vec<(&str, &str)> = ROLES
            .iter()
            .map(|role| {
                (
                    first[*role].mark.glyph.as_str(),
                    first[*role].mark.colour.as_str(),
                )
            })
            .collect();
        assert_eq!(
            from_store,
            [("crown", "rose"), ("key", "green"), ("pill", "teal")]
        );
        // Another store, as another run, gives the same.
        let (other, _) = crate::store::testing::store();
        assert_eq!(other.marks(&ROLES).unwrap(), first);
    }

    /// A glyph or colour added to the file changes no derived mark, nor
    /// the next free pair a collision takes.
    #[test]
    fn adding_a_glyph_or_a_colour_changes_no_derived_mark() {
        let names: Vec<String> = (0..DERIVED_PAIRS).map(|n| format!("role{n}")).collect();
        let roles: Vec<&str> = names.iter().map(String::as_str).collect();
        let before = resolve_in(mark_set(), &roles, &BTreeMap::new()).unwrap();
        let mut grown = mark_set().clone();
        grown.glyphs.push(Glyph {
            name: "newglyph".into(),
            path: "M0 0".into(),
        });
        grown.colours.push(Colour {
            name: "newcolour".into(),
            light: "#000000".into(),
            dark: "#ffffff".into(),
        });
        assert_eq!(
            resolve_in(&grown, &roles, &BTreeMap::new()).unwrap(),
            before
        );
    }

    #[test]
    fn two_unpicked_roles_on_one_pair_the_later_name_takes_the_next_free_pair() {
        let set = mark_set();
        // Find two names whose hash gives the same pair.
        let mut by_pair: BTreeMap<usize, String> = BTreeMap::new();
        let (a, b) = (0..10_000)
            .find_map(|n| {
                let name = format!("role{n}");
                let index = set.derived_index(&name);
                by_pair
                    .insert(index, name.clone())
                    .map(|earlier| (earlier, name))
            })
            .unwrap();
        let (first, later) = if a.as_bytes() < b.as_bytes() {
            (a, b)
        } else {
            (b, a)
        };
        let index = set.derived_index(&first);
        let marks = resolve(&[later.as_str(), first.as_str()], &BTreeMap::new()).unwrap();
        assert_eq!(marks[&first].mark, set.pair(index));
        assert_eq!(marks[&later].mark, set.pair((index + 1) % DERIVED_PAIRS));
        // A picked pair is skipped too.
        let mut picked = BTreeMap::new();
        picked.insert("other".to_string(), set.pair((index + 1) % DERIVED_PAIRS));
        let marks = resolve(&[later.as_str(), first.as_str(), "other"], &picked).unwrap();
        assert_eq!(marks[&later].mark, set.pair((index + 2) % DERIVED_PAIRS));
    }

    /// 192 roles fill the 192 pairs, each its own; a 193rd is refused, not
    /// given a pair another role holds.
    #[test]
    fn a_role_with_no_free_pair_is_refused_not_given_a_shared_mark() {
        let names: Vec<String> = (0..=DERIVED_PAIRS).map(|n| format!("role{n}")).collect();
        let roles: Vec<&str> = names.iter().map(String::as_str).collect();
        let full = resolve(&roles[..DERIVED_PAIRS], &BTreeMap::new()).unwrap();
        let pairs: BTreeSet<(&str, &str)> = full
            .values()
            .map(|m| (m.mark.glyph.as_str(), m.mark.colour.as_str()))
            .collect();
        assert_eq!(pairs.len(), DERIVED_PAIRS);
        let error = resolve(&roles, &BTreeMap::new()).unwrap_err().to_string();
        assert!(error.contains("no free mark"), "{error}");
        // Picked pairs count: 192 picks leave an unpicked role none.
        let picked: BTreeMap<String, Mark> = full
            .into_iter()
            .map(|(role, held)| (role, held.mark))
            .collect();
        assert!(resolve(&["latecomer"], &picked).is_err());
    }

    #[test]
    fn a_pick_is_stored_whole_refused_when_taken_or_unknown_and_audited() {
        let (store, _) = store();
        let before = store.marks(&ROLES).unwrap();
        // Only --glyph: the colour stays as the derived mark has it.
        let glyph = mark_set()
            .glyphs
            .iter()
            .find(|g| g.name != before["flywheel"].mark.glyph)
            .unwrap()
            .name
            .clone();
        let change = store
            .set_mark(&ROLES, "flywheel", Some(&glyph), None, "flywheel")
            .unwrap();
        assert_eq!(change.old, before["flywheel"].mark);
        assert_eq!(
            change.new,
            Mark {
                glyph: glyph.clone(),
                colour: before["flywheel"].mark.colour.clone()
            }
        );
        let after = store.marks(&ROLES).unwrap();
        assert_eq!(after["flywheel"].mark, change.new);
        assert!(after["flywheel"].picked);
        // Another role's pair, picked or derived, is refused with its name.
        let taken = |role: &str, mark: &Mark| {
            store
                .set_mark(&ROLES, role, Some(&mark.glyph), Some(&mark.colour), role)
                .unwrap_err()
                .to_string()
        };
        assert!(taken("surveyor", &change.new).contains("flywheel"));
        assert!(taken("flywheel", &after["switchyard"].mark).contains("switchyard"));
        // Unknown names, the fixed glyphs and an unknown role.
        for (glyph, colour) in [
            (Some("blob"), None),
            (Some("owner"), None),
            (Some("yard"), None),
            (None, Some("yellow")),
        ] {
            assert!(
                store
                    .set_mark(&ROLES, "surveyor", glyph, colour, "surveyor")
                    .is_err(),
                "{glyph:?} {colour:?}"
            );
        }
        assert!(
            store
                .set_mark(&ROLES, "nobody", Some("star"), None, "admin")
                .is_err()
        );
        let audited: Vec<(String, String, String)> = store
            .conn
            .prepare("SELECT actor, action, subject FROM audit")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(audited.len(), 1);
        assert_eq!(
            (audited[0].0.as_str(), audited[0].1.as_str()),
            ("flywheel", MARK_CHANGED)
        );
        let subject: serde_json::Value = serde_json::from_str(&audited[0].2).unwrap();
        assert_eq!(subject["role"], "flywheel");
        assert_eq!(subject["new"]["glyph"], glyph.as_str());
    }

    #[test]
    fn a_read_only_moves_forward() {
        let (store, _) = store();
        let topic = store
            .new_post(&crate::store::NewPost {
                sender: "owner".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: crate::store::PostKind::Note,
                ticket: None,
                reply_to: None,
                body: "Hello.".to_string(),
            })
            .unwrap()
            .id;
        assert_eq!(store.reads().unwrap().get(&topic), None);
        store.mark_read(topic, 9).unwrap();
        store.mark_read(topic, 4).unwrap();
        assert_eq!(store.reads().unwrap()[&topic], 9);
        store.mark_read(topic, 12).unwrap();
        assert_eq!(store.reads().unwrap()[&topic], 12);
    }

    #[test]
    fn a_read_moves_its_time_forward_with_the_same_post() {
        let (store, clock) = store();
        let topic = store
            .new_post(&crate::store::NewPost {
                sender: "owner".to_string(),
                addressee: Some("flywheel".to_string()),
                kind: crate::store::PostKind::Note,
                ticket: None,
                reply_to: None,
                body: "Hello.".to_string(),
            })
            .unwrap()
            .id;
        store.mark_read(topic, 9).unwrap();
        let first = store.now().0;
        assert_eq!(store.read_of(topic).unwrap(), Some((9, first)));
        clock.advance(std::time::Duration::from_secs(1));
        store.mark_read(topic, 9).unwrap();
        assert_eq!(store.read_of(topic).unwrap(), Some((9, first + 1_000)));
        clock.advance(std::time::Duration::from_secs(1));
        store.mark_read(topic, 4).unwrap();
        assert_eq!(store.read_of(topic).unwrap(), Some((9, first + 2_000)));
    }

    /// The migration seeds a row per thread at its newest post, so nothing
    /// is unread at the deploy; a thread written after it has none.
    #[test]
    fn the_migration_seeds_each_existing_thread_at_its_newest_post() {
        use crate::ports::clock::fake::FakeClock;
        use crate::types::Timestamp;
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let store = Store {
            conn,
            instance: crate::store::next_instance(),
            clock: std::sync::Arc::new(FakeClock::new(Timestamp(1_000))),
            ending: Default::default(),
            runner_up: std::cell::Cell::new(true),
            keep_hosts: std::cell::Cell::new(false),
            only_marked: Default::default(),
            routing: Default::default(),
            hints: Default::default(),
            forms: Default::default(),
            redactor: None,
            held: None,
            branch_heads: None,
            tools_repo: None,
            last_settings: Default::default(),
            activation: None,
            caller: None,
            caller_job: None,
            once_days: 7,
        };
        let all = super::super::MIGRATIONS;
        let upto = all
            .iter()
            .position(|(name, _)| name.ends_with("_reads_marks"))
            .unwrap();
        // `new_post` writes `posts.detail`, which a later migration adds:
        // apply that one before the writes, so reads_marks still runs after.
        let detail = all
            .iter()
            .find(|(name, _)| name.ends_with("_post_detail"))
            .unwrap();
        // And `posts.lane`, which H6's migration adds.
        let sends = all
            .iter()
            .find(|(name, _)| name.ends_with("_sends"))
            .unwrap();
        // `posts.major` likewise (roles.md R19).
        let major = all
            .iter()
            .find(|(name, _)| name.ends_with("_major_decisions"))
            .unwrap();
        // And the stand-up's tables, which a reply looks up (roles.md R20).
        let standup = all
            .iter()
            .find(|(name, _)| name.ends_with("_standup"))
            .unwrap();
        let before: Vec<_> = all[..upto]
            .iter()
            .chain([detail, sends, major, standup])
            .copied()
            .collect();
        store.migrate_with(&before).unwrap();
        let note = |body: &str| crate::store::NewPost {
            sender: "owner".to_string(),
            addressee: Some("flywheel".to_string()),
            kind: crate::store::PostKind::Note,
            ticket: None,
            reply_to: None,
            body: body.to_string(),
        };
        let old = store.new_post(&note("Old.")).unwrap().id;
        let reply = store
            .new_post(&crate::store::NewPost {
                sender: "flywheel".to_string(),
                addressee: None,
                kind: crate::store::PostKind::Reply,
                reply_to: Some(old),
                ..note("Yes.")
            })
            .unwrap()
            .id;
        store.migrate().unwrap();
        let new = store.new_post(&note("New.")).unwrap().id;
        let reads = store.reads().unwrap();
        assert_eq!(reads.get(&old), Some(&reply));
        assert_eq!(reads.get(&new), None);
    }
}
