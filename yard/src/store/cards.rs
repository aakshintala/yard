//! Cards from `yardd` to the owner (console-api.md Amendment 14, "Every card
//! `yardd` opens for the owner"): one rule for every post `yardd` addresses
//! to `owner`, and for a park whose taker is the owner.
//!
//! A card's text is its first line (the headline), one sentence on what it
//! means, its controls or the "Nothing is needed" line, and the evidence.
//! A park's `seen`, commands, log names and ids go to the post's `detail`,
//! which the console draws closed under "Show the detail".

use rusqlite::{OptionalExtension, params};

use super::posts::{CLOSES, HEADLINE_MAX, NewPost, OWNER, Post, PostKind};
use super::{Store, StoreError};
use crate::types::{TicketId, Timestamp};

/// The most bytes a post's text and detail hold together: what a post sent
/// through the console may hold.
pub const POST_MAX_BYTES: usize = 64 * 1024;

/// What a card's text may hold: half the limit, so the detail and the key
/// line keep the rest.
pub const BODY_MAX_BYTES: usize = POST_MAX_BYTES / 2;

/// A part of a first line: the template's own words, which are never cut
/// (a ticket's id is one), or a part filled in from data, which may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Words(String),
    Fill(String),
}

/// The template's words, kept whole.
pub fn words(text: impl Into<String>) -> Part {
    Part::Words(text.into())
}

/// A part filled in from data: a title, a check's name, a repo, a host.
pub fn fill(text: impl Into<String>) -> Part {
    let text: String = text.into();
    Part::Fill(text.replace(['\r', '\n'], " ").trim().to_string())
}

/// The shortest a cut part gets: one character and "…".
const CUT_MIN: usize = 4;

/// `text` cut at a character boundary to at most `max` bytes, ending "…".
fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    // No room for the ellipsis: nothing, not a mark that overruns the limit.
    if max < "…".len() {
        return String::new();
    }
    let mut end = max - "…".len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", text[..end].trim_end())
}

/// The first line of a card: its parts joined, and where that passes the
/// headline's 140 bytes, the filled-in parts cut, the longest first, each at
/// a character and ending with "…", until it fits. The template's words and
/// a ticket's id are never cut.
pub fn first_line(parts: &[Part]) -> String {
    let mut fills: Vec<String> = parts
        .iter()
        .map(|part| match part {
            Part::Words(text) | Part::Fill(text) => text.clone(),
        })
        .collect();
    loop {
        let total: usize = fills.iter().map(String::len).sum();
        if total <= HEADLINE_MAX {
            break;
        }
        let longest = parts
            .iter()
            .enumerate()
            .filter(|(i, part)| matches!(part, Part::Fill(_)) && fills[*i].len() > CUT_MIN)
            .max_by_key(|(i, _)| (fills[*i].len(), std::cmp::Reverse(*i)))
            .map(|(i, _)| i);
        let Some(i) = longest else {
            // Only the template's words are left: no template is that long,
            // and this keeps the line a headline whatever it holds.
            return super::posts::fit_headline(&fills.concat());
        };
        let target = fills[i]
            .len()
            .saturating_sub(total - HEADLINE_MAX)
            .max(CUT_MIN);
        fills[i] = cut(&fills[i], target);
    }
    fills.concat()
}

/// A ticket named as the rule names one: its title, with its id after.
pub fn ticket_parts(title: &str, id: TicketId) -> [Part; 2] {
    [fill(title), words(format!(" ({id})"))]
}

/// A duration in words: minutes, hours or days, never seconds.
pub fn duration_words(ms: i64) -> String {
    super::commitments::age_words(ms.max(0))
}

unsafe extern "C" {
    /// POSIX `tzset`: reread `TZ`. The `libc` crate does not declare it.
    fn tzset();
}

/// Set the time zone of this process, which is the zone the times on cards
/// are written in: `[console] time_zone`, an IANA name such as
/// `Europe/Berlin`, or none for the zone of the host `yardd` runs on. It
/// refuses a name the system's zone database does not hold. Call it before
/// any thread starts: it changes the process's environment.
pub fn set_process_zone(name: Option<&str>) -> Result<(), String> {
    let Some(name) = name else {
        return Ok(());
    };
    let shaped = !name.is_empty()
        && !name.starts_with('/')
        && !name.split('/').any(|part| part.is_empty() || part == "..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/_+-".contains(c));
    let known = shaped
        && [
            "/usr/share/zoneinfo",
            "/usr/share/lib/zoneinfo",
            "/etc/zoneinfo",
        ]
        .iter()
        .any(|root| std::path::Path::new(root).join(name).is_file());
    if !known {
        return Err(format!(
            "[console] time_zone is {name:?}: the system's zone database holds no such zone"
        ));
    }
    // SAFETY: called from `main` before a thread starts, so nothing else
    // reads or writes the environment while it changes.
    unsafe {
        std::env::set_var("TZ", name);
        tzset();
    }
    Ok(())
}

/// A time as the wall clock shows it: the day (a number that changes at
/// midnight), the hour and minute, and the month and day of the month.
struct Wall {
    day: i64,
    hour: i64,
    minute: i64,
    month: usize,
    mday: i64,
}

/// `at` on the wall clock of this process's time zone.
fn wall(at: Timestamp) -> Wall {
    let secs = at.0.div_euclid(1000) as libc::time_t;
    // SAFETY: `localtime_r` writes only the `tm` it is given, and both
    // pointers are valid for the call.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    Wall {
        day: i64::from(tm.tm_year) * 400 + i64::from(tm.tm_yday),
        hour: i64::from(tm.tm_hour),
        minute: i64::from(tm.tm_min),
        month: tm.tm_mon.clamp(0, 11) as usize,
        mday: i64::from(tm.tm_mday),
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// A time as a card shows it: the owner's local time, `14:05`, with the day
/// before it when it is not today, `5 Dec 14:05`.
pub fn clock_words(at: Timestamp, now: Timestamp) -> String {
    let (then, today) = (wall(at), wall(now));
    let hm = format!("{:02}:{:02}", then.hour, then.minute);
    match then.day == today.day {
        true => hm,
        false => format!("{} {} {hm}", then.mday, MONTHS[then.month]),
    }
}

/// A time and how long ago it was: `14:05, 2 hours ago`.
pub fn when_words(at: Timestamp, now: Timestamp) -> String {
    format!(
        "{}, {} ago",
        clock_words(at, now),
        duration_words(now.0 - at.0)
    )
}

/// The "Nothing is needed" line of a card with no control.
pub fn nothing_needed(why: &str) -> String {
    format!("Nothing is needed from you: {why}")
}

/// A control on a card and one line on its effect.
pub fn control(name: &str, effect: &str) -> String {
    format!("{name}: {effect}")
}

/// The "Ask <role>" control: a thread to that role with the card's first
/// line quoted.
pub fn ask(role: &str) -> String {
    control(
        &format!("Ask {role}"),
        &format!("starts a thread to {role} with this card quoted"),
    )
}

/// A card: what `yardd` puts in front of the owner.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct Card {
    /// What happened, as a sentence: the headline.
    pub first: String,
    /// One sentence on what is stopped or at risk.
    pub means: String,
    /// Each control with its effect, or the "Nothing is needed" line.
    pub act: Vec<String>,
    /// The facts the lines above rest on.
    pub evidence: Vec<String>,
    /// What goes under "Show the detail": `seen`, commands, logs, ids.
    pub detail: Option<String>,
    /// The key by which the card is found again, to close it or not to
    /// write it twice. It ends the stored detail and is never cut with it.
    pub key: Option<String>,
}

impl Card {
    /// The post's text: the first line, what it means, the controls or the
    /// "Nothing is needed" line, then the evidence as a list, each part its
    /// own paragraph.
    ///
    /// The text keeps [`BODY_MAX_BYTES`], so the detail and the key keep
    /// room: where a filled-in part (a reason, an owner's words) is too
    /// long, the longest of the means and the evidence lines is cut first.
    /// The first line and the controls are never cut.
    pub fn body(&self) -> String {
        let mut means = self.means.clone();
        let mut evidence = self.evidence.clone();
        loop {
            let body = self.compose(&means, &evidence);
            let excess = body.len().saturating_sub(BODY_MAX_BYTES);
            if excess == 0 {
                return body;
            }
            let longest = evidence
                .iter_mut()
                .chain(std::iter::once(&mut means))
                .max_by_key(|text| text.len())
                .filter(|text| !text.is_empty());
            let Some(text) = longest else {
                // Only the first line and the controls are left.
                return cut(&body, BODY_MAX_BYTES);
            };
            *text = cut(text, text.len().saturating_sub(excess));
        }
    }

    fn compose(&self, means: &str, evidence: &[String]) -> String {
        let mut parts = vec![self.first.clone()];
        parts.extend((!means.is_empty()).then(|| means.to_string()));
        parts.extend(self.act.iter().cloned());
        let lines: Vec<String> = evidence
            .iter()
            .filter(|line| !line.is_empty())
            .map(|line| format!("- {line}"))
            .collect();
        if !lines.is_empty() {
            parts.push(lines.join("\n"));
        }
        parts.join("\n\n")
    }

    /// The card found again by `key`: the stored detail ends with the line
    /// `card: <key>`.
    pub fn keyed(mut self, key: &str) -> Card {
        self.key = Some(key.to_string());
        self
    }

    /// What the post stores as its detail: the detail cut so that it and
    /// the text keep [`POST_MAX_BYTES`], then the key line, which is never
    /// cut. Empty for a card with neither; a post from `yardd` that is a
    /// card is the one with a stored detail.
    pub fn stored_detail(&self) -> String {
        fit_detail(
            &self.body(),
            self.detail.as_deref().unwrap_or(""),
            self.key.as_deref(),
        )
    }
}

fn key_line(key: &str) -> String {
    format!("card: {key}")
}

/// `detail` cut so that `body`, it and the `key` line after it keep
/// [`POST_MAX_BYTES`]; the key line is whole.
pub(super) fn fit_detail(body: &str, detail: &str, key: Option<&str>) -> String {
    let tail = key.map(key_line);
    let tail_len = tail.as_ref().map_or(0, |line| line.len() + 1);
    let room = POST_MAX_BYTES
        .saturating_sub(body.len())
        .saturating_sub(tail_len);
    let detail = cut(detail, room);
    match tail {
        Some(line) if detail.is_empty() => line,
        Some(line) => format!("{detail}\n{line}"),
        None => detail,
    }
}

/// Which open topic roots a key line names: `detail` ends with it.
const KEYED: &str = "(r.detail = ?1 OR substr(r.detail, -length(?1) - 1) = char(10) || ?1)";

impl Store {
    /// Write `card` as a `kind` post from `yardd` to `to`, about `ticket`,
    /// replying to `reply_to` when given: its first line is the headline,
    /// its text the body, its detail apart.
    pub fn write_card(
        &self,
        kind: PostKind,
        to: &str,
        ticket: Option<TicketId>,
        reply_to: Option<i64>,
        card: &Card,
    ) -> Result<Post, StoreError> {
        let tx = self.join()?;
        let body = card.body();
        let post = self.new_post_headed(
            &NewPost {
                sender: super::commitments::YARDD.to_string(),
                addressee: match reply_to {
                    Some(_) => None,
                    None => Some(to.to_string()),
                },
                kind,
                ticket,
                reply_to,
                body: body.clone(),
            },
            &[],
            &[],
            Some(&card.first),
        )?;
        let post = self.set_detail(post, Some(card.stored_detail()))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// Store `detail` on the post just written, redacted as its body is.
    pub(super) fn set_detail(
        &self,
        post: Post,
        detail: Option<String>,
    ) -> Result<Post, StoreError> {
        let Some(detail) = detail else {
            return Ok(post);
        };
        let detail = self.redacted(&detail);
        self.conn.execute(
            "UPDATE posts SET detail = ?2 WHERE id = ?1",
            params![post.id, detail],
        )?;
        Ok(Post {
            detail: Some(detail),
            ..post
        })
    }

    /// [`Store::write_card`] keyed by `key`, unless a post from `yardd` to
    /// `to` already carries it: in its detail, or in its body for one
    /// written before cards had a detail. Returns the post when it wrote.
    pub fn card_once(
        &self,
        kind: PostKind,
        to: &str,
        ticket: Option<TicketId>,
        key: &str,
        card: Card,
    ) -> Result<Option<Post>, StoreError> {
        // The check and the write are one transaction: two passes at the
        // same key cannot both see no card.
        let tx = self.join()?;
        let sent: bool = self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM posts r WHERE r.sender = 'yardd'
                 AND r.addressee = ?2 AND r.kind = ?3 AND ({KEYED} OR instr(r.body, ?4) > 0))"
            ),
            params![key_line(key), to, kind.word(), key],
            |row| row.get(0),
        )?;
        if sent {
            return Ok(None);
        }
        let post = self.write_card(kind, to, ticket, None, &card.keyed(key))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(post))
    }

    /// The open topic root from `yardd` to the owner keyed by `key`.
    pub fn open_card(&self, key: &str) -> Result<Option<i64>, StoreError> {
        self.open_card_or_legacy(key, None)
    }

    /// [`Store::open_card`], and an open post written before cards had a
    /// detail whose text starts with `legacy`.
    pub fn open_card_or_legacy(
        &self,
        key: &str,
        legacy: Option<&str>,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT r.id FROM posts r
                     WHERE r.topic IS NULL AND r.sender = 'yardd' AND r.addressee = ?3
                       AND ({KEYED} OR (?2 <> '' AND r.detail IS NULL
                                        AND substr(r.body, 1, length(?2)) = ?2))
                       AND NOT EXISTS (SELECT 1 FROM posts c
                                       WHERE c.topic = r.id AND {CLOSES})
                     ORDER BY r.id DESC LIMIT 1"
                ),
                params![key_line(key), legacy.unwrap_or(""), OWNER],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The card keyed by `key` (or the post [`Store::open_card_or_legacy`]
    /// finds by `legacy`) has ended: close its open topic from `yardd` with
    /// `text`, the one line saying what ended. Nothing when none is open.
    /// Returns the `closed` post.
    pub fn close_card(
        &self,
        key: &str,
        legacy: Option<&str>,
        text: &str,
    ) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        let Some(root) = self.open_card_or_legacy(key, legacy)? else {
            return Ok(None);
        };
        let closed = self.close_topic(root, super::commitments::YARDD, Some(text))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(closed))
    }

    /// Close every open failing-check card of `ticket` but the one for the
    /// head `keep`, with `why` saying what ended.
    pub fn close_red_checks(
        &self,
        ticket: TicketId,
        keep: Option<&str>,
        why: &str,
    ) -> Result<(), StoreError> {
        for (key, root) in self.open_cards(&red_check_prefix(ticket))? {
            if keep.is_some_and(|head| red_check_of(&key, ticket, head)) {
                continue;
            }
            self.close_topic(root, super::commitments::YARDD, Some(why))?;
        }
        Ok(())
    }

    /// The owner's alert that `ticket` can merge only past a failing check
    /// on `head`, written after the `ci_failed` park that needs it: once for
    /// each park (D-356-1). Nothing while an alert for this ticket and head
    /// is open, since it already asks for the same decision. A park that
    /// ended and came back on the same head is a new park: its alert is a
    /// new one that says so and names the closed one, which keeps its
    /// answer. Returns the post when it wrote.
    pub fn red_check_alert(
        &self,
        ticket: TicketId,
        head: &str,
        card: Card,
    ) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        let base = red_check_key(ticket, head);
        let open = self.open_cards(&base)?;
        if open.iter().any(|(key, _)| red_check_of(key, ticket, head)) {
            return Ok(None);
        }
        let events = self.events(ticket)?;
        let Some((last, reason)) = events.iter().rev().find_map(|event| {
            Some((
                event,
                super::parks::stop_reason(&event.name, &event.payload)?,
            ))
        }) else {
            return Ok(None);
        };
        let park = super::parks::run_start(&events, last, &reason).seq;
        let card = match self.last_red_check(ticket, head)? {
            Some(earlier) => Card {
                means: format!(
                    "{} The check failed again on this commit after the earlier alert, \
                     post {earlier}, was closed.",
                    card.means
                ),
                ..card
            },
            None => card,
        };
        let post = self.card_once(
            PostKind::Alert,
            super::OWNER,
            Some(ticket),
            &red_check_park_key(ticket, head, park),
            card,
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(post)
    }

    /// The latest failing-check alert of `ticket` at `head`, open or closed.
    fn last_red_check(&self, ticket: TicketId, head: &str) -> Result<Option<i64>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT r.id, r.detail FROM posts r
             WHERE r.topic IS NULL AND r.sender = 'yardd' AND r.addressee = 'owner'
               AND r.kind = ?1 AND instr(r.detail, ?2) > 0
             ORDER BY r.id DESC",
        )?;
        let rows: Vec<(i64, String)> = statement
            .query_map(
                params![
                    PostKind::Alert.word(),
                    key_line(&red_check_key(ticket, head))
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<Result<_, _>>()?;
        Ok(rows.into_iter().find_map(|(id, detail)| {
            let key = detail.lines().last()?.strip_prefix("card: ")?;
            red_check_of(key, ticket, head).then_some(id)
        }))
    }

    /// The open cards from `yardd` to the owner whose key starts with
    /// `prefix`, each as its key and root id.
    pub fn open_cards(&self, prefix: &str) -> Result<Vec<(String, i64)>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT r.id, r.detail FROM posts r
             WHERE r.topic IS NULL AND r.sender = 'yardd' AND r.addressee = ?1
               AND r.detail IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
             ORDER BY r.id"
        ))?;
        let rows: Vec<(i64, String)> = statement
            .query_map([OWNER], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let wanted = key_line(prefix);
        Ok(rows
            .into_iter()
            .filter_map(|(id, detail)| {
                let last = detail.lines().last()?;
                last.starts_with(&wanted)
                    .then(|| (last["card: ".len()..].to_string(), id))
            })
            .collect())
    }
}

/// A role's or the owner's name as a sentence starts with it.
pub fn cap(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "1 ticket waits" or "<n> tickets wait".
pub fn tickets_wait(n: usize) -> String {
    match n {
        1 => "1 ticket waits".to_string(),
        n => format!("{n} tickets wait"),
    }
}

/// Who moved a park to the owner, why, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub by: String,
    pub why: String,
    pub at: Timestamp,
}

/// The two controls parks.md gives the owner on a park it takes, each with
/// its effect.
pub fn park_controls() -> [String; 2] {
    [
        control(
            "Let it continue",
            "the ticket runs again from where it stopped, with your note if you give one",
        ),
        control(
            "Hand to a role",
            "the stop and this thread go to the role you pick, with your reason",
        ),
    ]
}

/// A park topic: to the owner, a card with the two controls; to a role, the
/// same first line and the role named as the one who has it. `detail` is
/// the park's fields in the form they have always had: reason, step,
/// `seen`, logs, the count and the commands that end it.
pub fn park_card(
    title: &str,
    id: TicketId,
    headline: &str,
    taker: &str,
    moved: Option<&Moved>,
    now: Timestamp,
    detail: String,
) -> Card {
    let [name, id_part] = ticket_parts(title, id);
    let first = first_line(&[name, id_part, words(" is stopped: "), fill(headline)]);
    let means = match moved {
        Some(moved) => format!(
            "{} handed it to {} at {}: {}",
            cap(&moved.by),
            match taker {
                super::posts::OWNER => "you".to_string(),
                role => role.to_string(),
            },
            clock_words(moved.at, now),
            moved.why.trim()
        ),
        None if taker == super::posts::OWNER => {
            "It waits on you: no role takes this kind of stop.".to_string()
        }
        None => format!("It waits on {taker}."),
    };
    let act = match taker {
        super::posts::OWNER => park_controls().to_vec(),
        role => vec![nothing_needed(&format!("{role} has it."))],
    };
    Card {
        first,
        means,
        act,
        evidence: Vec::new(),
        detail: Some(detail),
        key: None,
    }
}

/// A lane host, or the review worker, has had no worker past
/// `host_alert_secs`. `forgetter` is the role that forgets a host.
pub fn host_card(
    host: &str,
    review: bool,
    since: Timestamp,
    now: Timestamp,
    waiting: usize,
    forgetter: &str,
) -> Card {
    let when = clock_words(since, now);
    if review {
        return Card {
            first: first_line(&[
                words("The review worker has been unreachable since "),
                words(when),
            ]),
            means: "Reviews and verifies wait until it connects.".to_string(),
            act: vec![nothing_needed("Yard carries on when it connects.")],
            evidence: vec![format!("Down since {}", when_words(since, now))],
            detail: None,
            key: None,
        };
    }
    Card {
        first: first_line(&[
            fill(cap(host)),
            words(" has been unreachable since "),
            words(when),
        ]),
        means: format!("{} on it.", tickets_wait(waiting)),
        act: vec![
            "Nothing is needed while it may return.".to_string(),
            format!(
                "If it is gone for good, {forgetter} forgets it: its tickets stop and go to \
                 roles, and work on it that was not pushed is lost."
            ),
            ask(forgetter),
        ],
        evidence: vec![format!("Down since {}", when_words(since, now))],
        detail: Some(format!("yard host forget {host}")),
        key: None,
    }
}

/// How a host alert written before cards had a detail starts.
pub fn host_legacy_prefix(host: &str, review: bool) -> String {
    match review {
        true => "The review worker has not been connected for over ".to_string(),
        false => format!("Host {host} has had no worker for over "),
    }
}

/// The line that closes a host card when its worker registers.
pub fn host_back(host: &str, review: bool) -> String {
    match review {
        true => "The review worker is connected again".to_string(),
        false => format!("{} is reachable again", cap(host)),
    }
}

/// GitHub has not answered for `repo` for `open_ms`.
pub fn github_card(repo: &str, open_ms: i64, waiting: usize, detail: Option<&str>) -> Card {
    Card {
        first: first_line(&[
            words("GitHub has not answered for "),
            fill(repo),
            words(" for "),
            words(duration_words(open_ms)),
        ]),
        means: format!("{}.", tickets_wait(waiting)),
        act: vec![nothing_needed("Yard carries on when it answers.")],
        evidence: Vec::new(),
        detail: detail.map(str::to_string),
        key: None,
    }
}

/// A required check has been queued past the limit on a ticket's head.
pub fn queued_card(
    title: &str,
    id: TicketId,
    open_ms: i64,
    waiting: usize,
    detail: Option<&str>,
) -> Card {
    let [name, id_part] = ticket_parts(title, id);
    Card {
        first: first_line(&[
            words("CI has been queued for "),
            words(duration_words(open_ms)),
            words(" on "),
            name,
            id_part,
        ]),
        means: format!("{}.", tickets_wait(waiting)),
        act: vec![nothing_needed("Yard carries on when it starts.")],
        evidence: Vec::new(),
        detail: detail.map(str::to_string),
        key: None,
    }
}

/// The clearing note of a wait the owner was told of.
pub fn wait_cleared(name: &str, open_ms: i64) -> String {
    let (kind, what) = name.split_once(':').unwrap_or((name, ""));
    let took = duration_words(open_ms);
    match kind {
        "github" => format!("GitHub answers again for {what}, after {took}"),
        // The condition's age is not the queue's: the card gave that. It does
        // not say CI started: a new head or another stop clears it too.
        "ci-queued" => format!("Yard is no longer waiting on the queued CI for {what}"),
        _ => format!("The wait on {what} is over, after {took}"),
    }
}

/// A failed check, by name, linked when GitHub has a page for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedCheck {
    pub name: String,
    pub url: Option<String>,
}

/// A pull request can merge only past a failing check. `role` has the
/// failure.
pub fn red_check_card(
    title: &str,
    id: TicketId,
    pr: (i64, &str),
    checks: &[FailedCheck],
    role: &str,
    seen: &str,
) -> Card {
    let [name, id_part] = ticket_parts(title, id);
    let (number, url) = pr;
    Card {
        first: first_line(&[name, id_part, words(" can merge only past a failing check")]),
        means: "Yard will not merge it.".to_string(),
        act: vec![
            format!(
                "{} has the failure. Merging past it is yours alone, on GitHub: \
                 [pull request #{number}]({url})",
                cap(role)
            ),
            ask(role),
        ],
        evidence: checks
            .iter()
            .map(|check| match &check.url {
                Some(url) => format!("[{}]({url}) failed", check.name),
                None => format!("{} failed", check.name),
            })
            .collect(),
        detail: Some(seen.to_string()),
        key: None,
    }
}

/// The key of the failing-check card of `ticket` at head `head`.
pub fn red_check_key(ticket: TicketId, head: &str) -> String {
    format!("{}{head}", red_check_prefix(ticket))
}

/// The key of the failing-check alert of `ticket` at head `head` for the
/// park that began with event `park`.
pub fn red_check_park_key(ticket: TicketId, head: &str, park: i64) -> String {
    format!("{} park {park}", red_check_key(ticket, head))
}

/// Whether `key` is a failing-check card's of `ticket` at `head`: with a
/// park, or written before alerts had one.
fn red_check_of(key: &str, ticket: TicketId, head: &str) -> bool {
    let base = red_check_key(ticket, head);
    key.strip_prefix(&base)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(" park "))
}

fn red_check_prefix(ticket: TicketId) -> String {
    format!("red-check {ticket} head ")
}

/// Tokens in words: "12.4 of 12 million".
pub fn tokens_words(used: u64, cap: u64) -> String {
    let (scale, unit) = match cap.max(used) {
        n if n >= 1_000_000_000 => (1e9, " billion"),
        n if n >= 1_000_000 => (1e6, " million"),
        n if n >= 1_000 => (1e3, " thousand"),
        _ => (1.0, ""),
    };
    let short = |n: u64| {
        let value = n as f64 / scale;
        let text = format!("{value:.1}");
        text.strip_suffix(".0").map_or(text.clone(), str::to_string)
    };
    format!("{} of {}{unit}", short(used), short(cap))
}

/// A role reached its day's token cap; its work waits until `turns`.
pub fn token_cap_card(role: &str, used: u64, cap: u64, turns: Timestamp, now: Timestamp) -> Card {
    Card {
        first: first_line(&[
            fill(self::cap(role)),
            words(" has used its tokens for today"),
        ]),
        means: format!("Its work waits until {}.", clock_words(turns, now)),
        act: vec![ask(role)],
        evidence: vec![
            format!("Used {} tokens", tokens_words(used, cap)),
            "The cap is [max_tokens_per_day](#settings)".to_string(),
        ],
        detail: None,
        key: None,
    }
}

/// The line that closes a token-cap card when the UTC day turns.
pub fn tokens_back(role: &str) -> String {
    format!("A new day began: {} may work again", cap(role))
}

/// How an activation ended, in words.
pub fn ended_words(reason: &str) -> &'static str {
    match reason {
        "unsettled" => "without settling what it was started for",
        "timeout" => "out of time",
        "failed" => "with an error",
        "compacted" => "compacted without its state put back",
        _ => "badly",
    }
}

/// An activation ended badly twice and was not restarted. `doing` is what
/// it was doing in words; `looker` the role that looks at why.
pub fn failed_twice_card(role: &str, doing: Vec<Part>, reason: &str, looker: &str) -> Card {
    let mut parts = vec![fill(cap(role)), words(" failed twice on ")];
    parts.extend(doing);
    parts.push(words(" and was not restarted"));
    Card {
        first: first_line(&parts),
        means: "Yard will not start it again by itself.".to_string(),
        act: vec![format!("{} looks at why.", cap(looker)), ask(looker)],
        evidence: vec![format!("It ended {} both times", ended_words(reason))],
        detail: None,
        key: None,
    }
}

/// The most of an activation's writes the evidence line of its alert lists;
/// a longer list is whole under the detail, since the card's text is cut
/// to fit its post.
const WRITES_LINE_MAX: usize = 1000;

/// The lines of a compacted activation's alert that list its writes
/// (`docs/design/roles.md`, section 10): what it wrote between the
/// compaction and the stop is among them. A list too long for the line has
/// its first writes there and all of them in [`writes_detail`].
pub fn writes_evidence(id: i64, writes: &[String]) -> String {
    let joined = writes.join(", ");
    match (writes.is_empty(), joined.len() <= WRITES_LINE_MAX) {
        (true, _) => format!("A-{id} wrote nothing to the store"),
        (false, true) => format!("A-{id} wrote: {joined}"),
        (false, false) => {
            let mut shown = 0;
            let mut size = 0;
            for write in writes {
                size += write.len() + 2;
                if size > WRITES_LINE_MAX {
                    break;
                }
                shown += 1;
            }
            format!(
                "A-{id} wrote (every write is listed under the detail): {}, and {} more",
                writes[..shown].join(", "),
                writes.len() - shown
            )
        }
    }
}

/// Every write of a list [`writes_evidence`] cut, one to a line, for the
/// card's detail; none for a list that line holds whole. `room` is what
/// the detail may take of the post ([`fit_detail`] cuts the rest): a list
/// longer than it is grouped by what was written, with runs of consecutive
/// numbers as `P-5..P-9`, so that no write is cut.
pub fn writes_detail(id: i64, writes: &[String], room: usize) -> Option<String> {
    if writes.join(", ").len() <= WRITES_LINE_MAX {
        return None;
    }
    let lines = writes.join("\n");
    if lines.len() + 32 <= room {
        return Some(format!("A-{id} wrote:\n{lines}"));
    }
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for write in writes {
        let (what, ident) = write.rsplit_once(' ').unwrap_or(("", write));
        match groups.iter_mut().find(|(seen, _)| *seen == what) {
            Some((_, idents)) => idents.push(ident),
            None => groups.push((what, vec![ident])),
        }
    }
    let lines: Vec<String> = groups
        .iter()
        .map(|(what, idents)| format!("{what} {}", runs(idents)).trim().to_string())
        .collect();
    Some(format!("A-{id} wrote, grouped:\n{}", lines.join("\n")))
}

/// `idents` joined by commas, each run of three or more consecutive numbers
/// with one prefix (`P-5`, `P-6`, `P-7`) as `P-5..P-7`.
fn runs(idents: &[&str]) -> String {
    let split = |ident: &str| {
        let (prefix, number) = ident.rsplit_once('-')?;
        Some((prefix.to_string(), number.parse::<u64>().ok()?))
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < idents.len() {
        let mut end = at;
        if let Some((prefix, first)) = split(idents[at]) {
            while idents.get(end + 1).and_then(|next| split(next))
                == Some((prefix.clone(), first + (end - at) as u64 + 1))
            {
                end += 1;
            }
        }
        match end - at >= 2 {
            true => out.push(format!("{}..{}", idents[at], idents[end])),
            false => out.extend(idents[at..=end].iter().map(|ident| ident.to_string())),
        }
        at = end + 1;
    }
    out.join(", ")
}

/// An activation was stopped because its session was compacted without
/// its state put back, and was started again fresh. `doing` is what it was
/// doing in words; `writes` its writes.
pub fn compacted_card(role: &str, id: i64, doing: Vec<Part>, writes: &[String]) -> Card {
    let mut parts = vec![fill(cap(role)), words(" was compacted on ")];
    parts.extend(doing);
    parts.push(words(" and was started again fresh"));
    let mut card = Card {
        first: first_line(&parts),
        means: "What it wrote after the compaction may rest on context it had lost.".to_string(),
        act: vec![format!("{} checks each write listed below.", cap(role))],
        evidence: vec![
            "The harness compacted its session and yard activation restore did not run".to_string(),
            writes_evidence(id, writes),
        ],
        detail: None,
        key: None,
    };
    card.detail = writes_detail(id, writes, POST_MAX_BYTES.saturating_sub(card.body().len()));
    card
}

/// A role recorded an answer in the owner's name.
pub fn recorded_answer_card(role: &str, text: &str, said: Timestamp, now: Timestamp) -> Card {
    Card {
        first: first_line(&[fill(cap(role)), words(" recorded an answer as yours")]),
        means: "It counts as your answer from when you said it.".to_string(),
        act: vec![
            "If you did not say this, retract it under Settings, Answers recorded for you."
                .to_string(),
            ask(role),
        ],
        evidence: vec![
            format!("\"{}\"", text.trim()),
            format!("Said at {}", when_words(said, now)),
        ],
        detail: None,
        key: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::OWNER;

    #[test]
    fn a_list_over_the_details_room_is_grouped_and_loses_no_write() {
        // 6000 writes at 12 bytes a line are 72 KB, over the post's room.
        let writes: Vec<String> = (0..6000)
            .map(|n| format!("post P-{}", 1000 + 2 * n))
            .collect();
        assert!(writes.join("\n").len() > POST_MAX_BYTES);
        let card = compacted_card("surveyor", 7, vec![words("t-1")], &writes);
        let stored = card.stored_detail();
        assert!(card.body().len() + stored.len() <= POST_MAX_BYTES);
        assert!(!stored.contains('…'), "the detail was cut");
        let listed: std::collections::HashSet<&str> = stored
            .split(|c: char| c == ',' || c.is_whitespace())
            .collect();
        for write in &writes {
            let ident = write.rsplit(' ').next().unwrap();
            assert!(listed.contains(ident), "{ident} missing from the detail");
        }
    }

    #[test]
    fn consecutive_writes_are_a_range_in_a_grouped_detail() {
        let writes: Vec<String> = (1..=9000).map(|n| format!("post P-{n}")).collect();
        let detail = writes_detail(1, &writes, 20_000).unwrap();
        assert_eq!(detail, "A-1 wrote, grouped:\npost P-1..P-9000");
    }

    #[test]
    fn a_line_that_fits_is_left_whole() {
        let line = first_line(&[fill("Host"), words(" has been unreachable since 14:05")]);
        assert_eq!(line, "Host has been unreachable since 14:05");
    }

    #[test]
    fn a_long_title_is_cut_and_the_id_and_words_are_kept() {
        let title = "A very long title ".repeat(12);
        let [name, id] = ticket_parts(&title, TicketId(329));
        let line = first_line(&[name, id, words(" can merge only past a failing check")]);
        assert!(line.len() <= HEADLINE_MAX, "{} bytes: {line}", line.len());
        assert!(
            line.ends_with("… (t-329) can merge only past a failing check"),
            "{line}"
        );
        assert!(line.starts_with("A very long title"), "{line}");
    }

    #[test]
    fn the_longest_part_is_cut_first_and_a_short_one_is_kept() {
        let check = "integration-tests-on-every-supported-platform-and-toolchain ".repeat(3);
        let line = first_line(&[
            words("Main is red on "),
            fill("yard"),
            words(": "),
            fill(check.trim()),
            words(" failed"),
        ]);
        assert!(line.len() <= HEADLINE_MAX, "{line}");
        assert!(
            line.starts_with("Main is red on yard: integration-tests"),
            "{line}"
        );
        assert!(line.ends_with("… failed"), "{line}");
    }

    #[test]
    fn two_long_parts_are_both_cut_when_one_is_not_enough() {
        let a = "a".repeat(120);
        let b = "b".repeat(100);
        let line = first_line(&[fill(&a), words(" and "), fill(&b)]);
        assert!(line.len() <= HEADLINE_MAX, "{line}");
        assert!(line.contains(" and "), "{line}");
        assert!(line.matches('…').count() >= 1, "{line}");
    }

    #[test]
    fn a_cut_lands_on_a_character_boundary() {
        let title = "é".repeat(100);
        let [name, id] = ticket_parts(&title, TicketId(1));
        let line = first_line(&[name, id, words(" is stopped: The build job failed")]);
        assert!(line.len() <= HEADLINE_MAX);
        assert!(line.contains("… (t-1) is stopped"), "{line}");
    }

    #[test]
    fn a_body_is_its_parts_in_order() {
        let card = Card {
            first: "First".into(),
            means: "It means".into(),
            act: vec![nothing_needed("flywheel has it.")],
            evidence: vec!["one".into(), "two".into()],
            detail: Some("seen".into()),
            key: None,
        };
        assert_eq!(
            card.body(),
            "First\n\nIt means\n\nNothing is needed from you: flywheel has it.\n\n- one\n- two"
        );
        assert_eq!(card.stored_detail(), "seen");
        assert_eq!(card.keyed("k").stored_detail(), "seen\ncard: k");
    }

    const NOW: Timestamp = Timestamp(1_796_216_400_000);
    const HOUR: i64 = 3_600_000;
    const SHA: &str = "3f9c2a1b4d5e6f708192a3b4c5d6e7f8091a2b3c";
    const SEEN: &str = "error[E0425]: cannot find value `seen_marker` in this scope";

    fn moved() -> Moved {
        Moved {
            by: "flywheel".into(),
            why: "only you can rule on spend".into(),
            at: Timestamp(NOW.0 - HOUR),
        }
    }

    fn checks() -> Vec<FailedCheck> {
        vec![FailedCheck {
            name: "test (ubuntu-latest)".into(),
            url: Some("https://github.com/o/r/actions/runs/41822".into()),
        }]
    }

    /// Every card each builder makes, by name, fed the `seen` text, a full
    /// commit id and command lines wherever it takes them.
    fn every_card() -> Vec<(&'static str, Card)> {
        let detail =
            format!("reason: ci_failed\nstep: ci\nseen: {SEEN}\nhead {SHA}\nyard unpark t-5");
        let failed = vec![words("the thread "), fill("Fix the socket path")];
        vec![
            (
                "park to the owner, moved",
                park_card(
                    "Fix it",
                    TicketId(5),
                    "CI failed",
                    OWNER,
                    Some(&moved()),
                    NOW,
                    detail.clone(),
                ),
            ),
            (
                "park to the owner",
                park_card(
                    "Fix it",
                    TicketId(5),
                    "CI failed",
                    OWNER,
                    None,
                    NOW,
                    detail.clone(),
                ),
            ),
            (
                "park to a role",
                park_card(
                    "Fix it",
                    TicketId(5),
                    "CI failed",
                    "switchyard",
                    None,
                    NOW,
                    detail.clone(),
                ),
            ),
            (
                "host",
                host_card(
                    "lane-host",
                    false,
                    Timestamp(NOW.0 - 2 * HOUR),
                    NOW,
                    3,
                    "switchyard",
                ),
            ),
            (
                "review worker",
                host_card(
                    "review",
                    true,
                    Timestamp(NOW.0 - 2 * HOUR),
                    NOW,
                    0,
                    "switchyard",
                ),
            ),
            ("github", github_card("o/r", 45 * 60_000, 2, Some(SEEN))),
            (
                "queued",
                queued_card("Fix it", TicketId(5), 45 * 60_000, 1, Some(SEEN)),
            ),
            (
                "failing check",
                red_check_card(
                    "Fix it",
                    TicketId(5),
                    (42, "https://github.com/o/r/pull/42"),
                    &checks(),
                    "flywheel",
                    &format!("head {SHA}\n{SEEN}"),
                ),
            ),
            (
                "token cap",
                token_cap_card(
                    "builder",
                    12_400_000,
                    12_000_000,
                    Timestamp(NOW.0 + 5 * HOUR),
                    NOW,
                ),
            ),
            (
                "failed twice",
                failed_twice_card("builder", failed, "unsettled", "flywheel"),
            ),
            (
                "failed twice on a ticket",
                failed_twice_card(
                    "builder",
                    ticket_parts("Fix it", TicketId(5)).into(),
                    "timeout",
                    "flywheel",
                ),
            ),
            (
                "recorded answer",
                recorded_answer_card("surveyor", "Yes, install it.", Timestamp(NOW.0 - HOUR), NOW),
            ),
        ]
    }

    #[test]
    fn no_cards_text_holds_a_command_a_count_of_seconds_a_commit_id_or_seen() {
        let command = regex::Regex::new(r"\byard [a-z]").unwrap();
        let seconds = regex::Regex::new(r"\b\d+ ?(ms|s|secs?|seconds?|milliseconds?)\b").unwrap();
        let sha = regex::Regex::new(r"\b[0-9a-f]{40}\b").unwrap();
        for (name, card) in every_card() {
            let mut text = card.body();
            // The closing lines are the card's text too.
            text += &format!(
                "\n{}\n{}",
                host_back("lane-host", false),
                tokens_back("builder")
            );
            text += &format!("\n{}", wait_cleared("ci-queued:o/r", 45 * 60_000));
            assert!(!command.is_match(&text), "{name}: a command in {text}");
            assert!(!seconds.is_match(&text), "{name}: seconds in {text}");
            assert!(!sha.is_match(&text), "{name}: a commit id in {text}");
            assert!(!text.contains("seen_marker"), "{name}: seen in {text}");
            assert!(card.first.len() <= HEADLINE_MAX, "{name}: {}", card.first);
            assert!(
                text.starts_with(&card.first),
                "{name}: the text starts with its first line"
            );
        }
    }

    #[test]
    fn a_park_moved_to_the_owner_says_who_and_why_and_gives_both_controls() {
        let card = park_card(
            "Fix it",
            TicketId(5),
            "CI failed",
            OWNER,
            Some(&moved()),
            NOW,
            "reason: ci_failed".into(),
        );
        assert_eq!(card.first, "Fix it (t-5) is stopped: CI failed");
        let at = clock_words(Timestamp(NOW.0 - HOUR), NOW);
        assert_eq!(
            card.means,
            format!("Flywheel handed it to you at {at}: only you can rule on spend")
        );
        assert_eq!(
            card.act,
            vec![
                "Let it continue: the ticket runs again from where it stopped, with your note if you give one".to_string(),
                "Hand to a role: the stop and this thread go to the role you pick, with your reason".to_string(),
            ]
        );
        assert_eq!(card.detail.as_deref(), Some("reason: ci_failed"));
    }

    #[test]
    fn a_park_no_role_takes_waits_on_the_owner_with_both_controls() {
        let card = park_card(
            "Fix it",
            TicketId(5),
            "CI failed",
            OWNER,
            None,
            NOW,
            String::new(),
        );
        assert_eq!(
            card.means,
            "It waits on you: no role takes this kind of stop."
        );
        assert_eq!(card.act.to_vec(), park_controls().to_vec());
    }

    #[test]
    fn a_park_a_role_takes_needs_nothing_from_the_owner() {
        let card = park_card(
            "Fix it",
            TicketId(5),
            "CI failed",
            "switchyard",
            None,
            NOW,
            String::new(),
        );
        assert_eq!(card.first, "Fix it (t-5) is stopped: CI failed");
        assert_eq!(card.means, "It waits on switchyard.");
        assert_eq!(card.act, vec![nothing_needed("switchyard has it.")]);
    }

    #[test]
    fn the_host_card_says_since_when_and_who_forgets_it() {
        let since = Timestamp(NOW.0 - 2 * HOUR);
        let card = host_card("lane-host", false, since, NOW, 3, "switchyard");
        assert_eq!(
            card.first,
            format!(
                "Lane-host has been unreachable since {}",
                clock_words(since, NOW)
            )
        );
        assert_eq!(card.means, "3 tickets wait on it.");
        assert_eq!(card.act[0], "Nothing is needed while it may return.");
        assert!(
            card.act[1].starts_with("If it is gone for good, switchyard forgets it"),
            "{:?}",
            card.act
        );
        assert_eq!(card.act[2], ask("switchyard"));
        assert_eq!(card.detail.as_deref(), Some("yard host forget lane-host"));
        let review = host_card("review", true, since, NOW, 0, "switchyard");
        assert_eq!(
            review.first,
            format!(
                "The review worker has been unreachable since {}",
                clock_words(since, NOW)
            )
        );
        assert_eq!(review.means, "Reviews and verifies wait until it connects.");
        assert_eq!(
            review.act,
            vec![nothing_needed("Yard carries on when it connects.")]
        );
    }

    #[test]
    fn the_wait_cards_need_nothing() {
        let github = github_card("o/r", 45 * 60_000, 2, None);
        assert_eq!(
            github.first,
            "GitHub has not answered for o/r for 45 minutes"
        );
        assert_eq!(github.means, "2 tickets wait.");
        assert_eq!(
            github.act,
            vec![nothing_needed("Yard carries on when it answers.")]
        );
        let queued = queued_card("Fix it", TicketId(5), 45 * 60_000, 1, None);
        assert_eq!(
            queued.first,
            "CI has been queued for 45 minutes on Fix it (t-5)"
        );
        assert_eq!(queued.means, "1 ticket waits.");
        assert_eq!(
            queued.act,
            vec![nothing_needed("Yard carries on when it starts.")]
        );
    }

    #[test]
    fn the_failing_check_card_names_the_role_and_links_the_pull_request() {
        let long = "A title long enough that the first line cannot hold it whole ".repeat(4);
        let card = red_check_card(
            &long,
            TicketId(5),
            (42, "https://github.com/o/r/pull/42"),
            &checks(),
            "flywheel",
            "head x",
        );
        assert!(
            card.first
                .ends_with("… (t-5) can merge only past a failing check"),
            "{}",
            card.first
        );
        assert_eq!(card.means, "Yard will not merge it.");
        assert_eq!(
            card.act,
            vec![
                "Flywheel has the failure. Merging past it is yours alone, on GitHub: [pull request #42](https://github.com/o/r/pull/42)".to_string(),
                ask("flywheel"),
            ]
        );
        assert_eq!(
            card.evidence,
            vec![
                "[test (ubuntu-latest)](https://github.com/o/r/actions/runs/41822) failed"
                    .to_string()
            ]
        );
    }

    #[test]
    fn the_token_cap_card_links_the_setting() {
        let turns = Timestamp(NOW.0 + 5 * HOUR);
        let card = token_cap_card("builder", 12_400_000, 12_000_000, turns, NOW);
        assert_eq!(card.first, "Builder has used its tokens for today");
        assert_eq!(
            card.means,
            format!("Its work waits until {}.", clock_words(turns, NOW))
        );
        assert_eq!(card.act, vec![ask("builder")]);
        assert_eq!(
            card.evidence,
            vec![
                "Used 12.4 of 12 million tokens".to_string(),
                "The cap is [max_tokens_per_day](#settings)".to_string(),
            ]
        );
        assert!(!card.body().contains("Open Settings"));
    }

    #[test]
    fn the_failed_twice_card_names_the_role_and_carries_ask() {
        let long = "A ticket title far too long for one line of a headline ".repeat(4);
        let card = failed_twice_card(
            "builder",
            ticket_parts(&long, TicketId(5)).into(),
            "unsettled",
            "flywheel",
        );
        assert!(
            card.first
                .starts_with("Builder failed twice on A ticket title"),
            "{}",
            card.first
        );
        assert!(
            card.first.ends_with("… (t-5) and was not restarted"),
            "{}",
            card.first
        );
        assert_eq!(card.means, "Yard will not start it again by itself.");
        assert_eq!(
            card.act,
            vec!["Flywheel looks at why.".to_string(), ask("flywheel")]
        );
        assert!(card.act[1].starts_with("Ask flywheel: "));
    }

    #[test]
    fn the_recorded_answer_card_quotes_the_words_and_says_how_to_retract() {
        let said = Timestamp(NOW.0 - HOUR);
        let card = recorded_answer_card("surveyor", "  Yes, install it.\n", said, NOW);
        assert_eq!(card.first, "Surveyor recorded an answer as yours");
        assert_eq!(
            card.means,
            "It counts as your answer from when you said it."
        );
        assert_eq!(
            card.act,
            vec![
                "If you did not say this, retract it under Settings, Answers recorded for you."
                    .to_string(),
                ask("surveyor"),
            ]
        );
        assert_eq!(
            card.evidence,
            vec![
                "\"Yes, install it.\"".to_string(),
                format!("Said at {}", when_words(said, NOW))
            ]
        );
    }

    #[test]
    fn a_key_is_never_cut_with_a_long_detail() {
        let long = "d".repeat(POST_MAX_BYTES * 2);
        let card = Card {
            first: "First".into(),
            detail: Some(long),
            ..Card::default()
        }
        .keyed("red-check t-5 head abc");
        let stored = card.stored_detail();
        assert!(
            stored.ends_with("\ncard: red-check t-5 head abc"),
            "{}",
            &stored[stored.len() - 60..]
        );
        assert!(card.body().len() + stored.len() <= POST_MAX_BYTES);
        let bare = Card::default().keyed("k");
        assert_eq!(bare.stored_detail(), "card: k");
        assert_eq!(Card::default().stored_detail(), "");
    }

    #[test]
    fn a_long_body_is_cut_so_that_body_detail_and_key_keep_the_limit() {
        let long = "w".repeat(POST_MAX_BYTES * 2);
        let key = "recorded t-5";
        let cards = [
            // An owner's words, as the recorded-answer card holds them.
            recorded_answer_card("builder", &long, Timestamp(0), Timestamp(0)),
            // A park move's reason, in the means.
            park_card(
                "Fix it",
                TicketId(5),
                "the job failed",
                OWNER,
                Some(&Moved {
                    by: "flywheel".into(),
                    why: long.clone(),
                    at: Timestamp(0),
                }),
                Timestamp(0),
                long.clone(),
            ),
        ];
        for card in cards {
            let card = card.keyed(key);
            let body = card.body();
            let stored = card.stored_detail();
            assert!(
                body.len() + stored.len() <= POST_MAX_BYTES,
                "{} + {}",
                body.len(),
                stored.len()
            );
            assert!(
                stored.ends_with(&format!("card: {key}")),
                "the key is whole"
            );
            assert!(!stored.contains('…') || stored.len() > key.len() + 7);
            // The first line and the controls stay whole.
            assert!(body.starts_with(&card.first), "{}", &body[..80]);
            for control in &card.act {
                assert!(body.contains(control.as_str()), "{control}");
            }
        }
    }

    #[test]
    fn a_body_that_fills_the_limit_leaves_no_ellipsis_in_the_detail() {
        let body = "b".repeat(POST_MAX_BYTES);
        assert_eq!(fit_detail(&body, "some detail", None), "");
        assert_eq!(fit_detail(&body, "some detail", Some("k")), "card: k");
    }

    #[test]
    fn durations_are_never_seconds() {
        assert_eq!(duration_words(5_000), "1 minute");
        assert_eq!(duration_words(3 * 3_600_000), "3 hours");
    }
}
