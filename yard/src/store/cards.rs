//! Cards from `yardd` to the owner (console-api.md Amendment 14, "Every card
//! `yardd` opens for the owner"): one rule for every post `yardd` addresses
//! to `owner`, and for a park whose taker is the owner.
//!
//! A card's text is its first line (the headline), one sentence on what it
//! means, what is needed or the "Nothing is needed" line, and the evidence,
//! fitted to the one template of console-api.md ("One template for every
//! post `yardd` writes"). Its controls and their meanings, what did not fit,
//! a park's `seen`, commands, log names and ids go to the post's `detail`,
//! which the console draws closed under "Show the detail".

use rusqlite::{OptionalExtension, params};

use super::posts::{
    CLOSES, NewPost, OWNER, Post, PostKind, RESOLVED_DETAIL, RESOLVES, TEMPLATE_HEADLINE_CHARS,
    fit_text,
};
use super::role_names::is_marked;
use super::{Labels, Store, StoreError};
use crate::values::ids::{TicketId, Timestamp};

/// The most bytes a post's text and detail hold together: what a post sent
/// through the console may hold.
pub(crate) const POST_MAX_BYTES: usize = 64 * 1024;

/// What a card's text may hold: half the limit, so the detail and the key
/// line keep the rest.
pub(crate) const BODY_MAX_BYTES: usize = POST_MAX_BYTES / 2;

/// A part of a first line: the template's own words, which are never cut
/// (a ticket's id is one), or a part filled in from data, which may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Part {
    Words(String),
    Fill(String),
}

/// The template's words, kept whole.
pub(crate) fn words(text: impl Into<String>) -> Part {
    Part::Words(text.into())
}

/// A part filled in from data: a title, a check's name, a repo, a host.
pub(crate) fn fill(text: impl Into<String>) -> Part {
    let text: String = text.into();
    Part::Fill(text.replace(['\r', '\n'], " ").trim().to_string())
}

/// Around a filled-in part of a first line that is worded later.
const FILL_MARK: char = '\u{E003}';
const FILL_END: char = '\u{E004}';

/// The parts [`first_line`] marked in `line`, worded with `labels`.
fn marked_parts(line: &str, labels: &Labels) -> Vec<Part> {
    let mut parts = Vec::new();
    for piece in line.split_inclusive(FILL_END) {
        let (before, filled) = match piece.strip_suffix(FILL_END) {
            Some(piece) => piece.split_once(FILL_MARK).unwrap_or((piece, "")),
            None => (piece, ""),
        };
        parts.push(words(labels.word(before)));
        parts.push(fill(labels.word(filled)));
    }
    parts
}

/// The shortest a cut part gets, in characters: one character and "…".
const CUT_MIN: usize = 2;

/// `text` cut at a character boundary to at most `max` bytes, ending "…".
pub(crate) fn cut(text: &str, max: usize) -> String {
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

/// `text` cut to at most `max` characters, ending "…".
fn cut_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end())
}

/// The first line of a card: its parts joined, and where that passes the
/// headline's 70 characters, the filled-in parts cut, the longest first,
/// each ending with "…", until it fits. The template's words and a ticket's
/// id are never cut.
///
/// A line with a role's mark in it ([`Labels::marks`]) is not fitted: what
/// it is fitted to is not known. Its filled-in parts are marked too, and
/// [`Card::worded`] fits it.
pub(crate) fn first_line(parts: &[Part]) -> String {
    let marked = parts
        .iter()
        .any(|part| matches!(part, Part::Words(text) | Part::Fill(text) if is_marked(text)));
    if marked {
        return parts
            .iter()
            .map(|part| match part {
                Part::Words(text) => text.clone(),
                Part::Fill(text) => format!("{FILL_MARK}{text}{FILL_END}"),
            })
            .collect();
    }
    let mut fills: Vec<String> = parts
        .iter()
        .map(|part| match part {
            Part::Words(text) | Part::Fill(text) => text.clone(),
        })
        .collect();
    let chars = |text: &String| text.chars().count();
    loop {
        let total: usize = fills.iter().map(chars).sum();
        if total <= TEMPLATE_HEADLINE_CHARS {
            break;
        }
        let longest = parts
            .iter()
            .enumerate()
            .filter(|(i, part)| matches!(part, Part::Fill(_)) && chars(&fills[*i]) > CUT_MIN)
            .max_by_key(|(i, _)| (chars(&fills[*i]), std::cmp::Reverse(*i)))
            .map(|(i, _)| i);
        let Some(i) = longest else {
            // Only the template's words are left: no template is that long,
            // and this keeps the line a headline whatever it holds.
            return super::posts::fit_template(&fills.concat());
        };
        let target = chars(&fills[i])
            .saturating_sub(total - TEMPLATE_HEADLINE_CHARS)
            .max(CUT_MIN);
        fills[i] = cut_chars(&fills[i], target);
    }
    fills.concat()
}

/// A duration in words: minutes, hours or days, never seconds.
pub(crate) fn duration_words(ms: i64) -> String {
    super::commitments::age_words(ms.max(0))
}

unsafe extern "C" {
    /// POSIX `tzset`: reread `TZ`. The `libc` crate does not declare it.
    fn tzset();
}

/// Set the time zone of this process, which is the zone times are shown and
/// typed in: `[console] time_zone`, an IANA name such as `Europe/Berlin`, or
/// none for the zone of the host, whatever `TZ` the process was started
/// with. `yardd` and a command that prints its own times (`--direct`,
/// `--backup`) call it. It refuses a name the system's zone database does not
/// hold. Call it before any thread starts: it changes the process's
/// environment.
pub fn set_process_zone(name: Option<&str>) -> Result<(), String> {
    check_zone(name)?;
    // SAFETY: called from `main` before a thread starts, so nothing else
    // reads or writes the environment while it changes.
    unsafe {
        match name {
            Some(name) => std::env::set_var("TZ", name),
            None => std::env::remove_var("TZ"),
        }
        tzset();
    }
    Ok(())
}

/// Set the zone of a command that opens the store itself (`--direct`,
/// `--backup`), before it names a day: the config's `[console] time_zone`,
/// else the host's zone, never the one the shell's `TZ` names. Call it before
/// any thread starts, as [`set_process_zone`].
pub(crate) fn set_command_zone(name: Option<&str>) -> Result<(), String> {
    if name.is_some() {
        return set_process_zone(name);
    }
    if std::env::var_os("TZ").is_some() {
        // SAFETY: as in `set_process_zone`.
        unsafe {
            std::env::remove_var("TZ");
            tzset();
        }
    }
    Ok(())
}

/// Refuse a zone name the system's zone database does not hold, changing
/// nothing: what `set_process_zone` checks before it sets, and a reload
/// checks alone.
pub(crate) fn check_zone(name: Option<&str>) -> Result<(), String> {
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
    year: i64,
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
        year: i64::from(tm.tm_year) + 1900,
    }
}

/// The calendar day of `at` in the owner's time zone, `2026-12-24`.
pub(crate) fn local_date(at: Timestamp) -> String {
    let then = wall(at);
    format!("{:04}-{:02}-{:02}", then.year, then.month + 1, then.mday)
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
pub(crate) fn when_words(at: Timestamp, now: Timestamp) -> String {
    format!(
        "{}, {} ago",
        clock_words(at, now),
        duration_words(now.0 - at.0)
    )
}

/// The "Nothing is needed" line of a card with no control.
pub(crate) fn nothing_needed(why: &str) -> String {
    format!("Nothing is needed from you: {why}")
}

/// A control on a card and one line on its effect.
pub(crate) fn control(name: &str, effect: &str) -> String {
    format!("{name}: {effect}")
}

/// The "Ask <role>" control: a thread to that role with the card's first
/// line quoted.
pub(crate) fn ask(role: &str) -> String {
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
    /// What is needed and who does it, or the "Nothing is needed" line.
    pub(crate) act: Vec<String>,
    /// Each control with its effect: the card's buttons, which the detail
    /// names and the text does not.
    #[serde(default)]
    pub(crate) controls: Vec<String>,
    /// The facts the lines above rest on.
    pub evidence: Vec<String>,
    /// What goes under "Show the detail": `seen`, commands, logs, ids.
    pub(crate) detail: Option<String>,
    /// The key by which the card is found again, to close it or not to
    /// write it twice. It ends the stored detail and is never cut with it.
    pub(crate) key: Option<String>,
}

impl Card {
    /// This card, built with [`Labels::marks`], as `labels` word it: the
    /// owner's with the display names as they stand when it is written, a
    /// role's with the default, which gives ids. A card with no mark is
    /// left as it is.
    pub(crate) fn worded(&self, labels: &Labels) -> Card {
        let all = |lines: &[String]| lines.iter().map(|line| labels.word(line)).collect();
        Card {
            first: match self.first.contains(FILL_MARK) {
                true => first_line(&marked_parts(&self.first, labels)),
                false => labels.word(&self.first),
            },
            means: labels.word(&self.means),
            act: all(&self.act),
            controls: self.controls.clone(),
            evidence: all(&self.evidence),
            detail: self.detail.as_deref().map(|detail| labels.word(detail)),
            key: self.key.clone(),
        }
    }

    /// The post's text: the first line, what it means, what is needed or the
    /// "Nothing is needed" line, then the evidence as a list, each part its
    /// own paragraph, fitted to the one template: at most three lines below
    /// the headline, each at most 100 characters, at most 300 bytes in all
    /// ([`fit_text`]). What does not fit opens the stored detail.
    pub(crate) fn body(&self) -> String {
        fit_text(&self.compose()).0
    }

    /// The text before it is fitted.
    fn compose(&self) -> String {
        let mut parts = vec![self.first.clone()];
        parts.extend((!self.means.is_empty()).then(|| self.means.clone()));
        parts.extend(self.act.iter().cloned());
        let lines: Vec<String> = self
            .evidence
            .iter()
            .filter(|line| !line.is_empty())
            .map(|line| format!("- {line}"))
            .collect();
        if !lines.is_empty() {
            parts.push(lines.join("\n"));
        }
        parts.join("\n\n")
    }

    /// What the stored detail holds before the card's own detail and key:
    /// the controls, then what of the text did not fit.
    fn spilled(&self) -> String {
        let over = fit_text(&self.compose()).1;
        [self.controls.join("\n"), over]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// The bytes the post holds before the card's own detail: its text, the
    /// controls and what did not fit. What a writer gives the detail keeps
    /// [`POST_MAX_BYTES`] less this.
    pub(crate) fn held_len(&self) -> usize {
        let spilled = self.spilled();
        self.body().len() + spilled.len() + if spilled.is_empty() { 0 } else { 2 }
    }

    /// The card found again by `key`: the stored detail ends with the line
    /// `card: <key>`.
    pub(crate) fn keyed(mut self, key: &str) -> Card {
        self.key = Some(key.to_string());
        self
    }

    /// [`Card::stored_detail`] for a card with no key, `None` when empty: a
    /// park's notice.
    pub(crate) fn parked_detail(&self) -> Option<String> {
        Some(self.stored_detail()).filter(|detail| !detail.is_empty())
    }

    /// What the post stores as its detail: the controls, what of the text
    /// did not fit, then the detail, cut so that it and the text keep
    /// [`POST_MAX_BYTES`], then the key line, which is never cut. Empty for
    /// a card with none of them; a post from `yardd` that is a card is the
    /// one with a stored detail.
    pub(crate) fn stored_detail(&self) -> String {
        // What spilled is cut so that the card's own detail keeps up to
        // half of the room: a long line cannot push the detail out.
        let own = self.detail.clone().unwrap_or_default();
        let room = POST_MAX_BYTES
            .saturating_sub(self.body().len())
            .saturating_sub(self.key.as_deref().map_or(0, |key| key_line(key).len() + 1));
        let spilled = cut(
            &self.spilled(),
            room.saturating_sub(own.len().min(room / 2) + 2),
        );
        let detail = [spilled, own]
            .into_iter()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        fit_detail(&self.body(), &detail, self.key.as_deref())
    }
}

pub(super) fn key_line(key: &str) -> String {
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
    pub(crate) fn write_card(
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
            &card.first,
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
        // What did not fit the text was moved to the detail as it was
        // written: it stays first, and the key line last.
        let detail = match post.detail.as_deref().map(str::trim) {
            Some(over) if !over.is_empty() && !detail.starts_with(over) => {
                format!("{over}\n\n{detail}")
            }
            _ => detail,
        };
        let detail = self.keeping_hosts_of(&post.sender, || self.redacted(&detail))?;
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
    pub(crate) fn card_once(
        &self,
        kind: PostKind,
        to: &str,
        ticket: Option<TicketId>,
        key: &str,
        card: Card,
    ) -> Result<Option<Post>, StoreError> {
        self.card_once_for(kind, to, ticket, key, card, false)
    }

    /// Write a card once per key, including cards sent to an earlier recipient.
    pub(crate) fn card_once_for(
        &self,
        kind: PostKind,
        to: &str,
        ticket: Option<TicketId>,
        key: &str,
        card: Card,
        any_recipient: bool,
    ) -> Result<Option<Post>, StoreError> {
        // The check and the write are one transaction: two passes at the
        // same key cannot both see no card.
        let tx = self.join()?;
        let sent: bool = self.conn.query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM posts r WHERE r.sender = 'yardd'
                 AND (?5 OR r.addressee = ?2) AND r.kind = ?3 AND ({KEYED} OR instr(r.body, ?4) > 0))"
            ),
            params![key_line(key), to, kind.word(), key, any_recipient],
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

    /// The open, unresolved topic root from `yardd` to the owner keyed by
    /// `key`.
    pub(crate) fn open_card(&self, key: &str) -> Result<Option<i64>, StoreError> {
        self.open_card_or_legacy(key, None)
    }

    /// [`Store::open_card`], and an open post written before cards had a
    /// detail whose text starts with `legacy`.
    pub(crate) fn open_card_or_legacy(
        &self,
        key: &str,
        legacy: Option<&str>,
    ) -> Result<Option<i64>, StoreError> {
        self.open_card_for(key, legacy, false)
    }

    pub(crate) fn open_card_for(
        &self,
        key: &str,
        legacy: Option<&str>,
        any_recipient: bool,
    ) -> Result<Option<i64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT r.id FROM posts r
                     WHERE r.topic IS NULL AND r.sender = 'yardd' AND (?4 OR r.addressee = ?3)
                       AND ({KEYED} OR (?2 <> '' AND r.detail IS NULL
                                        AND substr(r.body, 1, length(?2)) = ?2))
                       AND NOT EXISTS (SELECT 1 FROM posts c
                                       WHERE c.topic = r.id AND {CLOSES})
                       AND NOT EXISTS (SELECT 1 FROM posts e WHERE {RESOLVES})
                     ORDER BY r.id DESC LIMIT 1"
                ),
                params![key_line(key), legacy.unwrap_or(""), OWNER, any_recipient],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The card keyed by `key` (or the post [`Store::open_card_or_legacy`]
    /// finds by `legacy`) has ended: close its open topic from `yardd` with
    /// `text`, the one line saying what ended. Nothing when none is open.
    /// Returns the `closed` post.
    pub(crate) fn close_card(
        &self,
        key: &str,
        legacy: Option<&str>,
        text: &str,
    ) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        let Some(root) = self.open_card_or_legacy(key, legacy)? else {
            return Ok(None);
        };
        let closed = self.resolve_topic(root, super::commitments::YARDD, Some(text))?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(closed))
    }

    /// The card keyed by `key` has ended, but its thread goes on: write the
    /// clearing line `text` in it as an `event` from `yardd`, which takes the
    /// alert out of Needs you and leaves the thread open for replies
    /// (console-api.md, "When it ends": resolving closes nothing). Nothing
    /// when none is open. The line is worded for who reads the thread
    /// ([`Store::worded_for`]). Returns the event.
    pub(crate) fn resolve_card(&self, key: &str, text: &str) -> Result<Option<Post>, StoreError> {
        self.resolve_card_for(key, text, false)
    }

    pub(crate) fn resolve_card_for(
        &self,
        key: &str,
        text: &str,
        any_recipient: bool,
    ) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        let root = if any_recipient {
            self.open_card_for(key, None, true)?
        } else {
            self.open_card(key)?
        };
        let Some(root) = root else {
            return Ok(None);
        };
        let root = self.post(root)?;
        let text = self.worded_for(root.id, text)?;
        let event = self.topic_event(&root, Some(root.id), text)?;
        self.conn.execute(
            "UPDATE posts SET detail = ?2 WHERE id = ?1",
            params![event.id, RESOLVED_DETAIL],
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(Post {
            detail: Some(RESOLVED_DETAIL.to_string()),
            ..event
        }))
    }

    /// The card keyed by `key` (or the post [`Store::open_card_or_legacy`]
    /// finds by `legacy`) gains a line: `text` in its thread as an `event`
    /// from `yardd`, which changes nothing else about it. Nothing when none
    /// is open. Returns the event.
    pub(crate) fn note_card(
        &self,
        key: &str,
        legacy: Option<&str>,
        text: &str,
    ) -> Result<Option<Post>, StoreError> {
        let tx = self.join()?;
        let Some(root) = self.open_card_or_legacy(key, legacy)? else {
            return Ok(None);
        };
        let root = self.post(root)?;
        let event = self.topic_event(&root, Some(root.id), text.to_string())?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(Some(event))
    }

    /// Close every open failing-check card of `ticket` but the one for the
    /// head `keep`, with `why` saying what ended.
    pub(crate) fn close_red_checks(
        &self,
        ticket: TicketId,
        keep: Option<&str>,
        why: &str,
    ) -> Result<(), StoreError> {
        for (key, root) in self.open_cards(&red_check_prefix(ticket))? {
            if keep.is_some_and(|head| red_check_of(&key, ticket, head)) {
                continue;
            }
            self.resolve_topic(root, super::commitments::YARDD, Some(why))?;
        }
        Ok(())
    }

    /// The open cards from `yardd` to the owner whose key starts with
    /// `prefix`, each as its key and root id.
    pub(crate) fn open_cards(&self, prefix: &str) -> Result<Vec<(String, i64)>, StoreError> {
        self.open_cards_to(Some(OWNER), prefix)
    }

    /// [`Store::open_cards`] to `to`, or to anyone when `to` is none.
    pub(crate) fn open_cards_to(
        &self,
        to: Option<&str>,
        prefix: &str,
    ) -> Result<Vec<(String, i64)>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT r.id, r.detail FROM posts r
             WHERE r.topic IS NULL AND r.sender = 'yardd' AND (?1 IS NULL OR r.addressee = ?1)
               AND r.detail IS NOT NULL
               AND NOT EXISTS (SELECT 1 FROM posts c WHERE c.topic = r.id AND {CLOSES})
               AND NOT EXISTS (SELECT 1 FROM posts e WHERE {RESOLVES})
             ORDER BY r.id"
        ))?;
        let rows: Vec<(i64, String)> = statement
            .query_map([to], |row| Ok((row.get(0)?, row.get(1)?)))?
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
pub(crate) fn cap(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "1 ticket waits" or "<n> tickets wait".
pub(crate) fn tickets_wait(n: usize) -> String {
    match n {
        1 => "1 ticket waits".to_string(),
        n => format!("{n} tickets wait"),
    }
}

/// Who moved a park to the owner, why, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Moved {
    pub(crate) by: String,
    pub(crate) why: String,
    pub(crate) at: Timestamp,
}

/// The two controls parks.md gives the owner on a park it takes, each with
/// its effect.
pub(crate) fn park_controls() -> [String; 2] {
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

/// What a stop's notice says (console-api.md, "A stop's notice"): the
/// ticket, the step it stopped in, the cause, what happened and the next
/// step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stop {
    pub(crate) id: TicketId,
    /// The ticket's full title, the detail's first line.
    pub(crate) title: String,
    /// The park's step as recorded; `None` for a park with none.
    pub(crate) step: Option<String>,
    /// The job's `summary`, the per-reason cause or the reason's headline.
    pub(crate) cause: String,
    /// What happened, in at most three sentences; empty when nothing more
    /// than the cause is known.
    pub(crate) happened: String,
    /// The `Next:` line.
    pub(crate) next: String,
}

/// A stop's headline: `<id> stopped in <step>: <cause>`, `stopped before
/// merge` for a park at merge and `stopped` for one with no step. Cut to the
/// headline's 70 characters in the cause only.
pub(crate) fn stop_headline(stop: &Stop) -> String {
    let at = match stop.step.as_deref().map(str::trim) {
        None | Some("") => "stopped".to_string(),
        Some("merge") => "stopped before merge".to_string(),
        Some(step) => format!("stopped in {step}"),
    };
    first_line(&[
        words(format!("{} {at}: ", stop.id)),
        fill(stop.cause.as_str()),
    ])
}

/// `next` without its trailing command: `Next: unpark it (yard unpark t-5).`
/// becomes `Next: unpark it.`.
fn without_command(next: &str) -> String {
    // Every parenthesis that opens with a command goes, `finding_stuck`'s two.
    let mut text = next.trim_end().to_string();
    while let Some(at) = text.find(" (yard ") {
        let Some(close) = text[at..].find(')').map(|close| at + close) else {
            break;
        };
        text.replace_range(at..=close, "");
    }
    text
}

/// A stop's notice to its taker. The headline; what happened, with who
/// handed it over and why when it was moved; the `Next:` line; to the owner
/// as taker, `controls` (the two of the park card unless the park offers
/// others), kept in the detail fold. It names no one it waits on: it goes to
/// the taker only. The detail opens `Ticket: <full title>`, then `detail`,
/// the park's fields in the form they have always had: reason, step, `seen`,
/// logs, the count and the commands that end it.
pub(crate) fn park_card(
    stop: &Stop,
    taker: &str,
    moved: Option<&Moved>,
    controls: Option<Vec<String>>,
    now: Timestamp,
    detail: String,
    labels: &Labels,
) -> Card {
    let mut means: Vec<String> = Vec::new();
    if !stop.happened.trim().is_empty() {
        means.push(stop.happened.trim().to_string());
    }
    if let Some(moved) = moved {
        let mut line = format!(
            "{} handed it to {} at {}",
            labels.start(&moved.by),
            match taker {
                super::posts::OWNER => "you".to_string(),
                role => role.to_string(),
            },
            clock_words(moved.at, now),
        );
        if !moved.why.trim().is_empty() {
            line += &format!(": {}", moved.why.trim());
        }
        means.push(line);
    }
    let controls = match taker {
        super::posts::OWNER => controls.unwrap_or_else(|| park_controls().to_vec()),
        _ => Vec::new(),
    };
    let mut ticket = format!("Ticket: {}", stop.title.replace(['\r', '\n'], " ").trim());
    // The owner's body holds no command (console-api.md): the `Next:` line
    // without its command, and the line whole in the detail.
    let next = match taker {
        super::posts::OWNER => without_command(&stop.next),
        _ => stop.next.clone(),
    };
    if next != stop.next {
        ticket = format!("{ticket}\n\n{}", stop.next);
    }
    Card {
        first: stop_headline(stop),
        means: means.join("\n\n"),
        act: vec![next],
        controls,
        evidence: Vec::new(),
        detail: Some(match detail.trim().is_empty() {
            true => ticket,
            false => format!("{ticket}\n\n{detail}"),
        }),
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
    forgetter: Option<&str>,
    labels: &Labels,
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
            controls: Vec::new(),
            evidence: vec![format!("Down since {}", when_words(since, now))],
            detail: None,
            key: None,
        };
    }
    Card {
        first: first_line(&[
            fill(cap(&crate::values::host_names::shown_host(host))),
            words(" has been unreachable since "),
            words(when),
        ]),
        means: format!("{} on it.", tickets_wait(waiting)),
        act: vec![match forgetter {
            Some(role) => format!(
                "Nothing is needed while it may return. If it is gone, {} forgets it.",
                labels.label(role)
            ),
            None => "Nothing is needed while it may return.".to_string(),
        }],
        controls: (forgetter.map(ask).into_iter())
            .chain([
                "Forgetting a host stops its tickets and hands them to roles; work on it that \
                 was not pushed is lost."
                    .to_string(),
            ])
            .collect(),
        evidence: vec![format!("Down since {}", when_words(since, now))],
        detail: Some(format!("yard host forget {host}")),
        key: None,
    }
}

/// `card` for a host whose worker `yardd` refused at `register`: the reason
/// is the card's evidence and its meaning, so the alert says what to do
/// (t-719).
pub(crate) fn host_refused(mut card: Card, reason: &str) -> Card {
    card.means = format!("{} Its worker was refused: {reason}.", card.means);
    card.evidence.push(format!("Refused: {reason}"));
    card
}

/// How a host alert written before cards had a detail starts.
pub(crate) fn host_legacy_prefix(host: &str, review: bool) -> String {
    match review {
        true => "The review worker has not been connected for over ".to_string(),
        false => format!("Host {host} has had no worker for over "),
    }
}

/// The line that closes a host card when its worker registers.
pub(crate) fn host_back(host: &str, review: bool) -> String {
    match review {
        true => "The review worker is connected again".to_string(),
        false => format!(
            "{} is reachable again",
            cap(&crate::values::host_names::shown_host(host))
        ),
    }
}

/// GitHub has not answered for `repo` for `open_ms`.
pub(crate) fn github_card(repo: &str, open_ms: i64, waiting: usize, detail: Option<&str>) -> Card {
    Card {
        first: first_line(&[
            words("GitHub has not answered for "),
            fill(repo),
            words(" for "),
            words(duration_words(open_ms)),
        ]),
        means: format!("{}.", tickets_wait(waiting)),
        act: vec![nothing_needed("Yard carries on when it answers.")],
        controls: Vec::new(),
        evidence: Vec::new(),
        detail: detail.map(str::to_string),
        key: None,
    }
}

/// A required check has been queued past the limit on a ticket's head.
pub(crate) fn queued_card(
    id: TicketId,
    open_ms: i64,
    waiting: usize,
    detail: Option<&str>,
) -> Card {
    Card {
        first: first_line(&[
            words(format!("{id}: CI has been queued for ")),
            words(duration_words(open_ms)),
        ]),
        means: format!("{}.", tickets_wait(waiting)),
        act: vec![nothing_needed("Yard carries on when it starts.")],
        controls: Vec::new(),
        evidence: Vec::new(),
        detail: detail.map(str::to_string),
        key: None,
    }
}

/// The clearing note of a wait the owner was told of.
pub(crate) fn wait_cleared(name: &str, open_ms: i64) -> String {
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

/// The key of the failing-check card of `ticket` at head `head`. `yardd`
/// no longer writes that card (a `ci_failed` park goes to its role alone);
/// the key finds the ones written before, so they still close themselves.
pub(crate) fn red_check_key(ticket: TicketId, head: &str) -> String {
    format!("{}{head}", red_check_prefix(ticket))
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
pub(crate) fn tokens_words(used: u64, cap: u64) -> String {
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
pub fn token_cap_card(
    role: &str,
    used: u64,
    cap: u64,
    turns: Timestamp,
    now: Timestamp,
    labels: &Labels,
) -> Card {
    Card {
        first: first_line(&[
            fill(labels.start(role)),
            words(" has used its tokens for today"),
        ]),
        means: format!("Its work waits until {}.", clock_words(turns, now)),
        act: Vec::new(),
        controls: vec![ask(role)],
        evidence: vec![
            format!("Used {} tokens", tokens_words(used, cap)),
            "The cap is [max_tokens_per_day](#settings)".to_string(),
        ],
        detail: None,
        key: None,
    }
}

/// The line that closes a token-cap card when the day turns.
pub(crate) fn tokens_back(role: &str, labels: &Labels) -> String {
    format!("A new day began: {} may work again", labels.start(role))
}

/// How an activation ended, in words.
pub(crate) fn ended_words(reason: &str) -> &'static str {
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
pub(crate) fn failed_twice_card(
    role: &str,
    host: &str,
    doing: Vec<Part>,
    reason: &str,
    looker: Option<&str>,
    labels: &Labels,
) -> Card {
    let mut parts = vec![fill(labels.start(role)), words(" failed twice on ")];
    parts.extend(doing);
    parts.push(words(" on "));
    parts.push(fill(crate::values::host_names::shown_host(host)));
    parts.push(words(", not restarted"));
    Card {
        first: first_line(&parts),
        means: format!("It ended {} both times.", ended_words(reason)),
        act: vec![match looker {
            Some(role) => format!("{} looks at why.", labels.start(role)),
            None => "Yard will not start it again by itself.".to_string(),
        }],
        controls: looker.map(ask).into_iter().collect(),
        evidence: Vec::new(),
        detail: None,
        key: None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::store::{
        OWNER, TEMPLATE_HEADLINE_CHARS, TEMPLATE_LINE_CHARS, TEMPLATE_LINES, TEMPLATE_TEXT_BYTES,
    };

    /// `text` keeps the one template: a headline of at most 70 characters,
    /// then at most three lines, each at most 100 characters, at most 300
    /// bytes in all.
    pub(crate) fn assert_budget(name: &str, text: &str) {
        let first = text.lines().next().unwrap_or_default();
        assert!(
            first.chars().count() <= TEMPLATE_HEADLINE_CHARS,
            "{name}: headline of {} characters: {first}",
            first.chars().count()
        );
        let lines: Vec<&str> = text
            .lines()
            .skip(1)
            .filter(|l| !l.trim().is_empty())
            .collect();
        assert!(
            lines.len() <= TEMPLATE_LINES,
            "{name}: {} lines: {text}",
            lines.len()
        );
        for line in &lines {
            assert!(
                line.chars().count() <= TEMPLATE_LINE_CHARS,
                "{name}: a line of {} characters: {line}",
                line.chars().count()
            );
        }
        assert!(
            text.len() <= TEMPLATE_TEXT_BYTES,
            "{name}: {} bytes: {text}",
            text.len()
        );
    }

    #[test]
    fn a_line_that_fits_is_left_whole() {
        let line = first_line(&[fill("Host"), words(" has been unreachable since 14:05")]);
        assert_eq!(line, "Host has been unreachable since 14:05");
    }

    /// A card with roles' marks is fitted when it is worded, to the names.
    #[test]
    fn a_marked_first_line_is_fitted_once_it_is_worded() {
        let marks = Labels::marks();
        let first = first_line(&[
            words("t-329: "),
            fill("A very long host name ".repeat(12)),
            words(" waits on "),
            fill(marks.label("switchyard")),
        ]);
        let card = Card {
            first,
            means: format!("{} has it.", marks.start("switchyard")),
            act: Vec::new(),
            controls: Vec::new(),
            evidence: Vec::new(),
            detail: None,
            key: None,
        };
        let card = card.worded(&Labels::default());
        assert_eq!(card.first.chars().count(), TEMPLATE_HEADLINE_CHARS);
        assert!(
            card.first.starts_with("t-329: A very long"),
            "{}",
            card.first
        );
        assert!(
            card.first.ends_with("… waits on switchyard"),
            "{}",
            card.first
        );
        assert_eq!(card.means, "Switchyard has it.");
    }

    #[test]
    fn a_long_name_is_cut_and_the_id_and_words_are_kept() {
        let name = "A very long host name ".repeat(12);
        let line = first_line(&[
            words("t-329: "),
            fill(&name),
            words(" can merge only past a failing check"),
        ]);
        assert_eq!(line.chars().count(), TEMPLATE_HEADLINE_CHARS, "{line}");
        assert!(line.starts_with("t-329: A very long"), "{line}");
        assert!(
            line.ends_with("… can merge only past a failing check"),
            "{line}"
        );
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
        assert!(line.chars().count() <= TEMPLATE_HEADLINE_CHARS, "{line}");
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
        assert!(line.chars().count() <= TEMPLATE_HEADLINE_CHARS, "{line}");
        assert!(line.contains(" and "), "{line}");
        assert_eq!(line.matches('…').count(), 2, "{line}");
    }

    #[test]
    fn a_cut_counts_characters_not_bytes() {
        let name = "é".repeat(100);
        let line = first_line(&[fill(&name), words(" (t-1) is stopped")]);
        assert_eq!(line.chars().count(), TEMPLATE_HEADLINE_CHARS, "{line}");
        assert!(line.ends_with("é… (t-1) is stopped"), "{line}");
    }

    #[test]
    fn a_body_is_its_parts_in_order() {
        let card = Card {
            first: "First".into(),
            means: "It means".into(),
            act: vec![nothing_needed("flywheel has it.")],
            controls: vec![ask("flywheel")],
            evidence: vec!["one".into(), "two".into()],
            detail: Some("seen".into()),
            key: None,
        };
        // The fourth line goes to the detail, after the controls.
        assert_eq!(
            card.body(),
            "First\n\nIt means\n\nNothing is needed from you: flywheel has it.\n\n- one"
        );
        let controls = ask("flywheel");
        assert_eq!(card.stored_detail(), format!("{controls}\n\n- two\n\nseen"));
        assert_eq!(
            card.keyed("k").stored_detail(),
            format!("{controls}\n\n- two\n\nseen\ncard: k")
        );
    }

    const NOW: Timestamp = Timestamp(1_796_216_400_000);
    const HOUR: i64 = 3_600_000;
    const SHA: &str = "3f9c2a1b4d5e6f708192a3b4c5d6e7f8091a2b3c";
    const SEEN: &str = "error[E0425]: cannot find value `seen_marker` in this scope";

    /// A `ci_failed` stop of t-5 in the ci step.
    fn stop() -> Stop {
        Stop {
            id: TicketId(5),
            title: "Fix it".into(),
            step: Some("ci".into()),
            cause: "ci-tests failed after a fix".into(),
            happened: String::new(),
            next: crate::store::stop_notice::next_line("ci_failed", TicketId(5)),
        }
    }

    fn moved() -> Moved {
        Moved {
            by: "flywheel".into(),
            why: "only you can rule on spend".into(),
            at: Timestamp(NOW.0 - HOUR),
        }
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
                    &stop(),
                    OWNER,
                    Some(&moved()),
                    None,
                    NOW,
                    detail.clone(),
                    &Default::default(),
                ),
            ),
            (
                "park to the owner",
                park_card(
                    &stop(),
                    OWNER,
                    None,
                    None,
                    NOW,
                    detail.clone(),
                    &Default::default(),
                ),
            ),
            (
                "park to a role",
                park_card(
                    &stop(),
                    "switchyard",
                    None,
                    None,
                    NOW,
                    detail.clone(),
                    &Default::default(),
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
                    Some("switchyard"),
                    &Default::default(),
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
                    Some("switchyard"),
                    &Default::default(),
                ),
            ),
            ("github", github_card("o/r", 45 * 60_000, 2, Some(SEEN))),
            (
                "queued",
                queued_card(TicketId(5), 45 * 60_000, 1, Some(SEEN)),
            ),
            (
                "token cap",
                token_cap_card(
                    "builder",
                    12_400_000,
                    12_000_000,
                    Timestamp(NOW.0 + 5 * HOUR),
                    NOW,
                    &Default::default(),
                ),
            ),
            (
                "failed twice",
                failed_twice_card(
                    "builder",
                    "execution-host",
                    failed,
                    "unsettled",
                    Some("flywheel"),
                    &Default::default(),
                ),
            ),
            (
                "failed twice on a ticket",
                failed_twice_card(
                    "builder",
                    "execution-host",
                    vec![words("t-5")],
                    "timeout",
                    Some("flywheel"),
                    &Default::default(),
                ),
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
                tokens_back("builder", &Labels::default())
            );
            text += &format!("\n{}", wait_cleared("ci-queued:o/r", 45 * 60_000));
            // A stop's `Next:` line names its command ("A stop's notice").
            let commands: Vec<&str> = text
                .lines()
                .filter(|line| !line.starts_with("Next: "))
                .collect();
            let commands = commands.join("\n");
            assert!(!command.is_match(&commands), "{name}: a command in {text}");
            assert!(!seconds.is_match(&text), "{name}: seconds in {text}");
            assert!(!sha.is_match(&text), "{name}: a commit id in {text}");
            assert!(!text.contains("seen_marker"), "{name}: seen in {text}");
            assert_budget(name, &card.body());
            assert!(
                text.starts_with(&card.first),
                "{name}: the text starts with its first line"
            );
        }
    }

    #[test]
    fn a_park_moved_to_the_owner_says_who_and_why_and_gives_both_controls() {
        let card = park_card(
            &stop(),
            OWNER,
            Some(&moved()),
            None,
            NOW,
            "reason: ci_failed".into(),
            &Default::default(),
        );
        assert_eq!(card.first, "t-5 stopped in ci: ci-tests failed after a fix");
        let at = clock_words(Timestamp(NOW.0 - HOUR), NOW);
        assert_eq!(
            card.means,
            format!("Flywheel handed it to you at {at}: only you can rule on spend")
        );
        assert_eq!(
            card.act,
            vec!["Next: read the failing check, then unpark with a ruling.".to_string()]
        );
        assert_eq!(card.controls, park_controls().to_vec());
        assert_eq!(
            card.detail.as_deref(),
            Some(
                "Ticket: Fix it\n\nNext: read the failing check, then unpark with a ruling \
                 (yard unpark t-5 --ruling <text>).\n\nreason: ci_failed"
            )
        );
        // The controls and the title are in the detail, not the text.
        let body = card.body();
        assert!(
            !body.contains("Let it continue") && !body.contains("Ticket:"),
            "{body}"
        );
        assert!(card.stored_detail().starts_with("Let it continue: "));
    }

    #[test]
    fn a_host_card_names_why_its_worker_was_refused() {
        let since = Timestamp(NOW.0 - 2 * HOUR);
        let why = "worker build a (0.1.0+a) is not yardd's b (0.1.0+b): upgrade the worker";
        let card = host_refused(
            host_card(
                "lane-host",
                false,
                since,
                NOW,
                3,
                Some("switchyard"),
                &Default::default(),
            ),
            why,
        );
        assert!(
            card.means
                .ends_with(&format!("Its worker was refused: {why}.")),
            "{}",
            card.means
        );
        assert_eq!(card.evidence.last().unwrap(), &format!("Refused: {why}"));
    }

    #[test]
    fn the_host_card_says_since_when_and_who_forgets_it() {
        let since = Timestamp(NOW.0 - 2 * HOUR);
        let card = host_card(
            "lane-host",
            false,
            since,
            NOW,
            3,
            Some("switchyard"),
            &Default::default(),
        );
        assert_eq!(
            card.first,
            format!(
                "Lane-host has been unreachable since {}",
                clock_words(since, NOW)
            )
        );
        assert_eq!(card.means, "3 tickets wait on it.");
        assert_eq!(
            card.act,
            vec!["Nothing is needed while it may return. If it is gone, switchyard forgets it."]
        );
        assert_eq!(card.controls[0], ask("switchyard"));
        assert_eq!(card.detail.as_deref(), Some("yard host forget lane-host"));
        let review = host_card(
            "review",
            true,
            since,
            NOW,
            0,
            Some("switchyard"),
            &Default::default(),
        );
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
        let queued = queued_card(TicketId(5), 45 * 60_000, 1, None);
        assert_eq!(queued.first, "t-5: CI has been queued for 45 minutes");
        assert_eq!(queued.means, "1 ticket waits.");
        assert_eq!(
            queued.act,
            vec![nothing_needed("Yard carries on when it starts.")]
        );
    }

    #[test]
    fn the_token_cap_card_links_the_setting() {
        let turns = Timestamp(NOW.0 + 5 * HOUR);
        let card = token_cap_card(
            "builder",
            12_400_000,
            12_000_000,
            turns,
            NOW,
            &Default::default(),
        );
        assert_eq!(card.first, "Builder has used its tokens for today");
        assert_eq!(
            card.means,
            format!("Its work waits until {}.", clock_words(turns, NOW))
        );
        assert!(card.act.is_empty());
        assert_eq!(card.controls, vec![ask("builder")]);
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
        let card = failed_twice_card(
            "coordinator",
            "execution-host",
            vec![words("t-924")],
            "unsettled",
            Some("flywheel"),
            &Default::default(),
        );
        assert_eq!(
            card.first,
            "Coordinator failed twice on t-924 on execution-host, not restarted"
        );
        assert_eq!(
            card.means,
            "It ended without settling what it was started for both times."
        );
        assert_eq!(card.act, vec!["Flywheel looks at why.".to_string()]);
        assert_eq!(card.controls, vec![ask("flywheel")]);
        assert!(!card.body().contains("Ask flywheel"));
        assert!(card.stored_detail().starts_with("Ask flywheel: "));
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
    fn a_long_body_is_fitted_and_body_detail_and_key_keep_the_limit() {
        let long = "w".repeat(POST_MAX_BYTES * 2);
        let key = "recorded t-5";
        let cards = [
            // A park move's reason, in the means.
            park_card(
                &stop(),
                OWNER,
                Some(&Moved {
                    by: "flywheel".into(),
                    why: long.clone(),
                    at: Timestamp(0),
                }),
                None,
                Timestamp(0),
                long.clone(),
                &Default::default(),
            ),
        ];
        for card in cards {
            let card = card.keyed(key);
            let body = card.body();
            let stored = card.stored_detail();
            assert_budget("long", &body);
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
            // The first line stays whole, and the controls open the detail.
            assert!(body.starts_with(&card.first), "{body}");
            for control in &card.controls {
                assert!(stored.contains(control.as_str()), "{control}");
            }
        }
    }

    /// The opening line the owner's copy of an alert gets keeps its own
    /// line: with it, the failed-twice card of #8960 keeps the template.
    #[test]
    fn the_failed_twice_card_with_its_opening_keeps_the_template() {
        let mut card = failed_twice_card(
            "coordinator",
            "execution-host",
            vec![words("t-924")],
            "unsettled",
            Some("coordinator"),
            &Default::default(),
        );
        card.means = format!(
            "This is about coordinator, which would have had it.\n\n{}",
            card.means
        );
        let body = card.body();
        assert_budget("failed twice", &body);
        assert_eq!(
            body,
            "Coordinator failed twice on t-924 on execution-host, not restarted\n\n\
             This is about coordinator, which would have had it.\n\n\
             It ended without settling what it was started for both times.\n\n\
             Coordinator looks at why."
        );
    }

    /// Every card, fed the longest names and words it takes, keeps the one
    /// template.
    #[test]
    fn every_card_fed_long_words_keeps_the_template() {
        let long = "word ".repeat(80);
        let at = Timestamp(NOW.0 - 30 * HOUR);
        let stop = Stop {
            title: long.clone(),
            cause: long.clone(),
            happened: long.clone(),
            step: Some(long.clone()),
            ..stop()
        };
        let moved = Moved {
            why: long.clone(),
            ..moved()
        };
        let cards = [
            park_card(
                &stop,
                OWNER,
                Some(&moved),
                None,
                NOW,
                long.clone(),
                &Default::default(),
            ),
            park_card(
                &stop,
                "switchyard",
                Some(&moved),
                None,
                NOW,
                long.clone(),
                &Default::default(),
            ),
            host_refused(
                host_card(&long, false, at, NOW, 300, Some(&long), &Default::default()),
                &long,
            ),
            host_card(
                "review",
                true,
                at,
                NOW,
                0,
                Some("switchyard"),
                &Default::default(),
            ),
            github_card(&long, 300 * HOUR, 300, Some(&long)),
            queued_card(TicketId(123_456), 300 * HOUR, 300, Some(&long)),
            token_cap_card(&long, u64::MAX, u64::MAX, at, NOW, &Default::default()),
            failed_twice_card(
                &long,
                "execution-host",
                vec![words("t-123456")],
                "compacted",
                Some(&long),
                &Default::default(),
            ),
            failed_twice_card(
                "builder",
                "execution-host",
                vec![words("the thread "), fill(&long)],
                "x",
                Some("flywheel"),
                &Default::default(),
            ),
        ];
        for card in cards {
            assert_budget(&card.first, &card.body());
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
