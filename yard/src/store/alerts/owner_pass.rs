//! The owner's cards of one pass (console-api.md, Alerts a role acts on):
//! alerts raised in the window after `yardd` started, judged once it has
//! passed, and alerts whose role went quiet. More than three due at once go
//! to the owner as one card.

use rusqlite::params;

use super::{ROW, row_alert};
use crate::store::cards::{BODY_MAX_BYTES, Card, cut};
use crate::store::posts::{OWNER, Post, PostKind};
use crate::store::{Store, StoreError};

/// The most owner cards one pass writes one by one; more go as one card.
const BATCH_AFTER: usize = 3;

impl Store {
    /// Send the owner each alert due in this pass: one raised in the window
    /// after `yardd` started whose role is not there once the window has
    /// passed, and one whose cause is open and whose role has not written
    /// on it for `minutes`, counted from the alert or the role's last post
    /// on it, whichever is later. More than three go as one card. A
    /// failed-twice alert open for 60 minutes is reminded first
    /// (`failing`). Returns the cards written.
    pub(crate) fn alert_owner_quiet(&self, minutes: u32) -> Result<Vec<Post>, StoreError> {
        self.joined(|| {
            // First, so that an alert reminded here is not also due below.
            self.gather_failing()?;
            let mut cards = self.remind_failing()?;
            let mut due = self.due_after_start()?;
            let ids: Vec<i64> = self
                .conn
                .prepare(
                    "SELECT id FROM role_alerts
                     WHERE ended_at IS NULL AND owner IS NULL AND post IS NOT NULL ORDER BY id",
                )?
                .query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            for id in ids {
                if due.iter().any(|(due, _)| *due == id) {
                    continue;
                }
                if let Some(opening) = self.quiet_opening(id, minutes)? {
                    due.push((id, opening));
                }
            }
            if due.len() <= BATCH_AFTER {
                for (id, opening) in &due {
                    cards.push(self.owner_card_of(*id, opening, None)?);
                }
            } else {
                cards.extend(self.owner_batches(&due)?);
            }
            Ok(cards)
        })
    }

    /// The alerts raised to a role in the window after `yardd` started,
    /// with the opening of their owner's card, once that window has passed:
    /// each whose role is not there now. Judged once a start.
    fn due_after_start(&self) -> Result<Vec<(i64, String)>, StoreError> {
        let Some((started, false)) = self.service_start()? else {
            return Ok(Vec::new());
        };
        if self.now().0 < started + self.present_ms() {
            return Ok(Vec::new());
        }
        let alerts: Vec<(i64, String, Option<String>)> = self
            .conn
            .prepare(
                "SELECT id, role, away FROM role_alerts
                 WHERE ended_at IS NULL AND owner IS NULL AND post IS NOT NULL ORDER BY id",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut due = Vec::new();
        for (id, role, away) in alerts {
            if !self.reachable(&role, away.as_deref())? && !self.backup_alert_over(id)? {
                let opening = format!(
                    "{} would have had this and is not running.",
                    self.labels()?.start(&role)
                );
                due.push((id, self.opening_about(&role, opening)));
            }
        }
        self.conn
            .execute("UPDATE service_start SET judged = 1 WHERE id = 1", [])?;
        Ok(due)
    }

    /// The owner's cards for `due`: more than one alert is "<n> things wait
    /// on you", a line per alert with its first line, its opening and a link
    /// to the role's thread. Each alert counts as sent.
    fn owner_batches(&self, due: &[(i64, String)]) -> Result<Vec<Post>, StoreError> {
        // A card keeps `BODY_MAX_BYTES`: lines that would not fit go on
        // the next card, so none is cut away.
        let mut chunks: Vec<Vec<(i64, String)>> = Vec::new();
        let mut size = 0;
        let mut links = 0;
        for (id, line) in self.batch_lines(due)? {
            size += line.len() + 4;
            links += link_of(&line).len() + 1;
            // The links are the card's one line of text, so they must fit
            // it whole: the detail is plain text and opens nothing.
            match chunks.last_mut() {
                Some(chunk) if size <= BODY_MAX_BYTES / 2 && links <= LINKS_MAX => {
                    chunk.push((id, line))
                }
                _ => {
                    size = line.len() + 4;
                    links = link_of(&line).len() + 1;
                    chunks.push(vec![(id, line)]);
                }
            }
        }
        chunks
            .iter()
            .map(|chunk| match chunk.as_slice() {
                [(id, _)] => {
                    let opening = due.iter().find(|(due, _)| due == id).map(|(_, o)| o);
                    self.owner_card_of(*id, opening.map_or("", String::as_str), None)
                }
                _ => self.owner_batch(chunk),
            })
            .collect()
    }

    /// The line of each alert of `due`: its card's first line, its opening
    /// and a link to the role's thread, cut so that the link stays.
    fn batch_lines(&self, due: &[(i64, String)]) -> Result<Vec<(i64, String)>, StoreError> {
        let mut lines = Vec::new();
        for (id, opening) in due {
            let alert = self.conn.query_row(
                &format!("SELECT {ROW} FROM role_alerts WHERE id = ?1"),
                [id],
                row_alert,
            )?;
            let card: String =
                self.conn
                    .query_row("SELECT card FROM role_alerts WHERE id = ?1", [id], |row| {
                        row.get(0)
                    })?;
            let card = serde_json::from_str::<Card>(&card)?.worded(&self.labels()?);
            let link = alert.post.map_or(String::new(), |post| format!(" #{post}"));
            // The link first: a line cut to the template's width keeps it.
            let text = format!("{}: {}", cut(&card.first, 600), cut(opening, 300));
            lines.push((*id, format!("{link} {text}").trim().to_string()));
        }
        Ok(lines)
    }

    /// One owner's card for the alerts `lines`: "<n> things wait on you".
    fn owner_batch(&self, lines: &[(i64, String)]) -> Result<Post, StoreError> {
        let due = lines;
        let lines: Vec<String> = lines.iter().map(|(_, line)| line.clone()).collect();
        let ids: Vec<String> = due.iter().map(|(id, _)| id.to_string()).collect();
        // The body holds every alert's link on one line, where it opens;
        // the line of each alert is in the detail.
        let links: Vec<&str> = due.iter().map(|(_, line)| link_of(line)).collect();
        let card = Card {
            first: format!("{} things wait on you", due.len()),
            means: format!("Open {}", links.join(" ")),
            act: Vec::new(),
            controls: Vec::new(),
            evidence: Vec::new(),
            detail: Some(format!("{}\n\nalerts {}", lines.join("\n"), ids.join(", "))),
            key: None,
        }
        .keyed(&format!("owner alerts {}", ids.join(",")));
        let post = self.write_card(PostKind::Alert, OWNER, None, None, &card)?;
        for (id, _) in due {
            self.conn.execute(
                "UPDATE role_alerts SET owner = ?2 WHERE id = ?1",
                params![id, post.id],
            )?;
        }
        Ok(post)
    }

    /// The owner's card `card` of an alert that just ended, when no other
    /// alert it stands for is open: a card for several alerts closes with
    /// the last of them.
    pub(in crate::store) fn owner_card_done(
        &self,
        card: Option<i64>,
    ) -> Result<Option<i64>, StoreError> {
        let Some(card) = card else {
            return Ok(None);
        };
        let open: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM role_alerts WHERE owner = ?1 AND ended_at IS NULL)",
            [card],
            |row| row.get(0),
        )?;
        Ok((!open).then_some(card))
    }
}

/// The most bytes the links of one batch card hold: its one line of text.
const LINKS_MAX: usize = 90;

/// The `#post` link a batch line starts with, or nothing.
fn link_of(line: &str) -> &str {
    match line.split(' ').next() {
        Some(link) if link.starts_with('#') => link,
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::store::alerts::{AlertKind, Raise};
    use crate::store::cards::Card;
    use crate::store::posts::Post;
    use crate::store::testing::store;
    use crate::store::{Store, StoreError};

    const MINUTE: Duration = Duration::from_secs(60);

    /// A card's text and its detail: lines past the template's three are
    /// kept in the detail.
    fn whole(post: &Post) -> String {
        format!(
            "{}\n{}",
            post.body,
            post.detail.as_deref().unwrap_or_default()
        )
    }

    fn raise(store: &Store, key: &str) -> Result<Option<Post>, StoreError> {
        store.raise_alert(Raise {
            kind: AlertKind::GithubRepo,
            key: key.to_string(),
            card: Card {
                first: format!("GitHub has not answered for {key}"),
                means: "One ticket waits.".to_string(),
                act: vec!["Nothing is needed from you: switchyard has it.".to_string()],
                controls: Vec::new(),
                evidence: Vec::new(),
                detail: None,
                key: None,
            },
            ticket: None,
            subject: None,
            away: None,
        })
    }

    fn owner_alerts(store: &Store) -> Vec<Post> {
        let ids: Vec<i64> = store
            .conn
            .prepare(
                "SELECT id FROM posts WHERE addressee = 'owner' AND kind = 'alert' ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        ids.into_iter().map(|id| store.post(id).unwrap()).collect()
    }

    #[test]
    fn absent_chief_alert_reaches_owner_with_opening_command() {
        let (store, _) = store();
        let mut routing = crate::store::testing::routing();
        routing.roles.push("chief".to_string());
        routing.set_up.push("chief".to_string());
        routing.alerts.github_repo = crate::values::authority::RoleList::of(&["chief"]);
        let store = store.with_routing(routing).with_chief(Some("chief"));
        let post = raise(&store, "github:chief-test").unwrap().unwrap();
        assert_eq!(post.addressee, "owner");
        assert!(
            whole(&post).contains("Run yard-chief on the home for help."),
            "{}",
            whole(&post)
        );
    }

    #[test]
    fn no_not_there_card_inside_the_start_window_and_one_still_due_is_judged_after() {
        let (store, clock) = store();
        store.service_started().unwrap();
        // switchyard has no wait and no activation can start for it.
        let to_role = raise(&store, "github:a").unwrap().unwrap();
        assert_eq!(to_role.addressee, "switchyard", "present after the start");
        assert!(owner_alerts(&store).is_empty());
        clock.advance(10 * MINUTE);
        assert!(store.alert_owner_quiet(60).unwrap().is_empty(), "inside");
        assert!(owner_alerts(&store).is_empty());
        clock.advance(10 * MINUTE);
        let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        assert!(
            card.body
                .contains("Switchyard would have had this and is not running."),
            "{}",
            card.body
        );
        // Judged once: a later alert goes by the rule as it stands.
        assert!(store.alert_owner_quiet(60).unwrap().is_empty());
    }

    #[test]
    fn a_role_present_when_the_start_window_ends_keeps_its_alert() {
        let (store, clock) = store();
        store.service_started().unwrap();
        raise(&store, "github:a").unwrap().unwrap();
        clock.advance(15 * MINUTE);
        store.waiter_opened("switchyard", None).unwrap();
        clock.advance(5 * MINUTE);
        assert!(store.alert_owner_quiet(60).unwrap().is_empty());
        assert!(owner_alerts(&store).is_empty());
    }

    #[test]
    fn more_than_three_cards_due_in_one_pass_go_as_one() {
        let (store, clock) = store();
        store.waiter_opened("switchyard", None).unwrap();
        let roots: Vec<i64> = ["github:a", "github:b", "github:c", "github:d"]
            .iter()
            .map(|key| raise(&store, key).unwrap().unwrap().id)
            .collect();
        clock.advance(61 * MINUTE);
        let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        assert!(
            card.body.starts_with("4 things wait on you"),
            "{}",
            card.body
        );
        for (root, key) in roots.iter().zip(["a", "b", "c", "d"]) {
            assert!(card.body.contains(&format!("#{root}")), "{}", card.body);
            assert!(
                whole(&card).contains(&format!(
                    "GitHub has not answered for github:{key}: Switchyard has had this for"
                )) && whole(&card).contains(&format!("#{root}")),
                "{}",
                whole(&card)
            );
        }
        // Each counts as sent.
        clock.advance(61 * MINUTE);
        assert!(store.alert_owner_quiet(60).unwrap().is_empty());
        assert_eq!(owner_alerts(&store).len(), 1);
        // The card closes with the last of its alerts.
        store
            .end_alerts("github:a", "GitHub answers again")
            .unwrap();
        assert!(store.topic(card.id).unwrap().open);
        for key in ["github:b", "github:c", "github:d"] {
            store.end_alerts(key, "GitHub answers again").unwrap();
        }
        assert!(!store.topic(card.id).unwrap().open);
    }

    #[test]
    fn alerts_straight_to_the_owner_each_have_a_card_and_only_linked_ones_batch() {
        let (store, clock) = store();
        // No wait, no activation: the role is not there, so each goes at
        // once as its own card, with its controls and no role thread.
        for key in ["github:a", "github:b", "github:c", "github:d"] {
            let card = raise(&store, key).unwrap().unwrap();
            assert_eq!(card.addressee, "owner");
            assert!(card.body.contains("Nothing is needed"), "{}", card.body);
        }
        assert_eq!(owner_alerts(&store).len(), 4);
        assert!(store.alert_owner_quiet(60).unwrap().is_empty());
        // A mixed pass: four alerts with a role thread batch, each line
        // linked, and the one straight to the owner stays its own card.
        store.waiter_opened("switchyard", None).unwrap();
        let roots: Vec<i64> = ["github:e", "github:f", "github:g", "github:h"]
            .iter()
            .map(|key| raise(&store, key).unwrap().unwrap().id)
            .collect();
        let own = store
            .raise_alert(Raise {
                kind: AlertKind::GithubRepo,
                key: "github:i".to_string(),
                card: Card {
                    first: "About the role".to_string(),
                    means: "x".to_string(),
                    act: vec!["Do it.".to_string()],
                    ..Card::default()
                },
                ticket: None,
                subject: Some("switchyard".to_string()),
                away: None,
            })
            .unwrap()
            .unwrap();
        assert!(own.body.contains("Do it."), "{}", own.body);
        clock.advance(61 * MINUTE);
        let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        assert!(
            card.body.starts_with("4 things wait on you"),
            "{}",
            card.body
        );
        for root in roots {
            assert!(
                whole(&card).contains(&format!("#{root}")),
                "{}",
                whole(&card)
            );
        }
        assert!(!card.body.contains("About the role"), "{}", card.body);
        assert_eq!(owner_alerts(&store).len(), 6);
    }

    #[test]
    fn an_alert_straight_to_the_owner_still_copies_to_the_roles_after_the_first() {
        let (store, _clock) = store();
        let mut routing = store.routing.clone();
        routing.alerts.github_repo =
            crate::values::authority::RoleList::of(&["switchyard", "flywheel"]);
        let store = store.with_routing(routing);
        raise(&store, "github:a").unwrap();
        assert_eq!(store.alert_copies("github:a").unwrap().len(), 1);
    }

    #[test]
    fn a_condition_alert_for_an_absent_role_is_kept_and_reaches_the_owner() {
        let (store, clock) = store();
        store.condition_set("github:r", &[], None).unwrap();
        clock.advance(31 * MINUTE);
        assert_eq!(store.alert_due_conditions(30).unwrap(), 1);
        assert!(store.open_alert("github:r").unwrap().is_some(), "kept");
        // Raised once, and the owner has it.
        assert_eq!(store.alert_due_conditions(30).unwrap(), 0);
        let [card] = owner_alerts(&store).try_into().unwrap();
        assert!(card.body.contains("not running"), "{}", card.body);
    }

    #[test]
    fn a_host_alerts_away_address_still_counts_after_the_start_window() {
        let (store, clock) = store();
        store.service_started().unwrap();
        let wait = store.waiter_opened("switchyard", Some("10.0.0.2")).unwrap();
        store
            .raise_alert(Raise {
                kind: AlertKind::GithubRepo,
                key: "github:a".to_string(),
                card: Card {
                    first: "a host".to_string(),
                    means: "x".to_string(),
                    act: vec!["Nothing.".to_string()],
                    ..Card::default()
                },
                ticket: None,
                subject: None,
                away: Some("10.0.0.2".to_string()),
            })
            .unwrap();
        clock.advance(10 * MINUTE);
        let _ = wait; // still open: the remote waiter is the failed host's
        clock.advance(11 * MINUTE);
        let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        assert!(card.body.contains("not running"), "{}", card.body);
    }

    #[test]
    fn an_alert_from_before_the_restart_is_judged_when_the_window_ends() {
        let (store, clock) = store();
        store.waiter_opened("switchyard", None).unwrap();
        raise(&store, "github:a").unwrap().unwrap();
        // The restart: the wait is gone and the role does not come back.
        store.waiters_reset().unwrap();
        store.service_started().unwrap();
        clock.advance(21 * MINUTE);
        let [card] = store.alert_owner_quiet(60).unwrap().try_into().unwrap();
        assert!(card.body.contains("not running"), "{}", card.body);
    }

    #[test]
    fn a_batch_too_long_for_a_card_goes_on_a_second_card_with_every_link() {
        let (store, clock) = store();
        store.waiter_opened("switchyard", None).unwrap();
        let mut roots = Vec::new();
        for n in 0..40 {
            let root = store
                .raise_alert(Raise {
                    kind: AlertKind::GithubRepo,
                    key: format!("github:{n}"),
                    card: Card {
                        first: format!("{n} {}", "long ".repeat(200)),
                        means: "x".to_string(),
                        act: vec!["Nothing.".to_string()],
                        ..Card::default()
                    },
                    ticket: None,
                    subject: None,
                    away: None,
                })
                .unwrap()
                .unwrap();
            roots.push(root.id);
        }
        clock.advance(61 * MINUTE);
        let cards = store.alert_owner_quiet(60).unwrap();
        assert!(cards.len() > 1);
        let all: String = cards.iter().map(whole).collect();
        let bodies: String = cards.iter().map(|card| card.body.as_str()).collect();
        for root in &roots {
            assert!(bodies.contains(&format!("#{root}")), "#{root}: {bodies}");
        }
        for root in roots {
            assert!(all.contains(&format!("#{root} ")), "#{root}: {all}");
        }
        let count = all.matches("Switchyard has had this for").count();
        assert_eq!(count, 40, "{all}");
    }

    #[test]
    fn three_cards_due_in_one_pass_go_one_by_one() {
        let (store, clock) = store();
        store.waiter_opened("switchyard", None).unwrap();
        for key in ["github:a", "github:b", "github:c"] {
            raise(&store, key).unwrap().unwrap();
        }
        clock.advance(61 * MINUTE);
        assert_eq!(store.alert_owner_quiet(60).unwrap().len(), 3);
    }
}
