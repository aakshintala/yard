//! The two owner questions about a rented lane host, and what a yes to each
//! records on the machine's row (machines.md sections 2 and 4).
//!
//! Edit it for: a question's words or fields, who may file or answer one,
//! and what the yes writes. Whether a question is needed is decided in the
//! service's `machines.rs`; nothing here calls a rental service.

use super::machines::RentedMachine;
use super::{
    AnswerSubject, KeepItem, NewPost, OWNER, Post, PostKind, QuestionBody, QuestionState, Store,
    StoreError,
};

const RENT: &str = "Rent a machine";
const DELETE: &str = "Delete a rented machine";
const RENT_YES: &str = "A. Yes, rent it";
const DELETE_YES: &str = "A. Yes, delete it";

/// `wanted` on a machine's row (machines.md section 3), and after a yes to
/// its deletion.
pub const UP: &str = "up";
pub const ASLEEP: &str = "asleep";
pub const DELETED: &str = "deleted";

/// What a `spend` question asks: every field a yes copies to the row.
#[derive(Debug, Clone, PartialEq)]
pub struct RentAsk {
    pub host: String,
    pub service: String,
    pub size: String,
    /// Dollars an hour while it runs.
    pub hourly_price: f64,
    /// Dollars a month while it is stopped.
    pub storage_price: f64,
    /// The plan as the service names it; empty when it names none.
    pub plan: String,
    /// Dollars a calendar month.
    pub monthly_limit: f64,
}

/// What a `deletion` question asks. `lost` is one line per ticket placed
/// there, with its work that is not pushed.
#[derive(Debug, Clone, PartialEq)]
pub struct DeleteAsk {
    pub host: String,
    pub machine: i64,
    pub service: String,
    pub size: String,
    pub lost: Vec<String>,
}

/// Dollars as a person reads them: `$40`, `$12.50`, `$0.036`.
pub fn dollars(amount: f64) -> String {
    let cents = format!("{amount:.2}");
    if amount.fract() == 0.0 {
        format!("${amount:.0}")
    } else if cents.parse() == Ok(amount) {
        format!("${cents}")
    } else {
        format!("${amount}")
    }
}

fn field<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.strip_prefix(name)?.strip_prefix(": ")
}

fn amount(line: &str, name: &str) -> Option<f64> {
    let amount: f64 = field(line, name)?.parse().ok()?;
    (amount.is_finite() && amount >= 0.0).then_some(amount)
}

impl RentAsk {
    pub fn question(&self) -> String {
        let Self {
            host,
            service,
            size,
            hourly_price,
            storage_price,
            plan,
            monthly_limit,
        } = self;
        let asleep = match *storage_price {
            0.0 => "nothing while it sleeps".to_string(),
            price => format!("{} a month while it sleeps", dollars(price)),
        };
        let needs = match plan.as_str() {
            "" => format!("{service} names no plan it needs."),
            plan => format!("Needs {service}'s {plan} plan, which you buy yourself."),
        };
        let named = if plan.is_empty() { "none" } else { plan };
        serde_json::json!({
            "topic": RENT, "keep_list": true, "title": "Rent a machine for yard?",
            "context": [
                format!(
                    "Service {service}, size `{size}`. {} an hour while it runs, {asleep}. {needs} \
                     Yard will use at most {} a month.",
                    dollars(*hourly_price), dollars(*monthly_limit),
                ),
                format!(
                    "Yard will start and stop it without asking, put it on your private network \
                     where it can reach only yard, and give it a worker token for `{host}` and \
                     yard's own access to your repos. {service} can read what is on its disk."
                ),
                format!("Host: {host}"),
                format!("Service: {service}"),
                format!("Size: {size}"),
                format!("Price an hour in dollars: {hourly_price}"),
                format!("Storage price a month in dollars: {storage_price}"),
                format!("Plan: {named}"),
                format!("Limit a month in dollars: {monthly_limit}"),
            ],
            "options": [
                {"key": "A", "label": "Yes, rent it", "recommended": false,
                 "body": ["Yard may spend up to the limit on this one machine, at this size and price."]},
                {"key": "B", "label": "No", "recommended": false,
                 "body": ["Nothing is rented and nothing is spent."]}
            ],
            "recommendation": "Check the price and the limit before you choose."
        })
        .to_string()
    }

    pub fn from_body(body: &str) -> Option<Self> {
        let q = QuestionBody::parse(body).ok()?;
        let [_, _, host, service, size, hourly, storage, plan, limit] = q.context.as_slice() else {
            return None;
        };
        let ask = Self {
            host: field(host, "Host")?.into(),
            service: field(service, "Service")?.into(),
            size: field(size, "Size")?.into(),
            hourly_price: amount(hourly, "Price an hour in dollars")?,
            storage_price: amount(storage, "Storage price a month in dollars")?,
            plan: match field(plan, "Plan")? {
                "none" => String::new(),
                plan => plan.into(),
            },
            monthly_limit: amount(limit, "Limit a month in dollars")?,
        };
        (QuestionBody::parse(&ask.question()).ok()? == q).then_some(ask)
    }
}

impl DeleteAsk {
    pub fn question(&self) -> String {
        let Self {
            host,
            machine,
            service,
            size,
            lost,
        } = self;
        let mut context = lost.clone();
        context.extend([
            format!(
                "{service} deletes the machine and its disk, and neither can be recovered. \
                 Tickets placed there park as `host_lost`. Renting it again needs a new yes."
            ),
            format!("Host: {host}"),
            format!("Machine: {machine}"),
            format!("Service: {service}"),
            format!("Size: {size}"),
        ]);
        serde_json::json!({
            "topic": DELETE, "keep_list": true,
            "title": format!("Delete the rented machine {host} and its disk?"),
            "context": context,
            "options": [
                {"key": "A", "label": "Yes, delete it", "recommended": false,
                 "body": ["The disk is lost, with any work on it that is not pushed."]},
                {"key": "B", "label": "No", "recommended": false,
                 "body": ["The machine and its disk stay as they are."]}
            ],
            "recommendation": "Read what is not pushed before you choose."
        })
        .to_string()
    }

    pub fn from_body(body: &str) -> Option<Self> {
        let q = QuestionBody::parse(body).ok()?;
        let [lost @ .., _, host, machine, service, size] = q.context.as_slice() else {
            return None;
        };
        let ask = Self {
            host: field(host, "Host")?.into(),
            machine: field(machine, "Machine")?.parse().ok()?,
            service: field(service, "Service")?.into(),
            size: field(size, "Size")?.into(),
            lost: lost.to_vec(),
        };
        (QuestionBody::parse(&ask.question()).ok()? == q).then_some(ask)
    }
}

/// The keep-list item a machine question asks for, by its reserved topic.
fn asks_for(body: &str) -> Option<KeepItem> {
    match QuestionBody::parse(body).ok()?.topic.as_str() {
        RENT => Some(KeepItem::Spend),
        DELETE => Some(KeepItem::Deletion),
        _ => None,
    }
}

/// Whether `body` is one of the two questions, or claims to be.
pub fn machine_question(body: &str) -> bool {
    asks_for(body).is_some()
}

/// Refuse a question if another redaction changed its identity or terms.
pub(super) fn check_redacted_machine_question(before: &str, after: &str) -> Result<(), StoreError> {
    let valid = match (RentAsk::from_body(before), RentAsk::from_body(after)) {
        (Some(a), Some(b)) => a == b,
        _ => match (DeleteAsk::from_body(before), DeleteAsk::from_body(after)) {
            (Some(a), Some(b)) => {
                a.host == b.host
                    && a.machine == b.machine
                    && a.service == b.service
                    && a.size == b.size
            }
            _ => false,
        },
    };
    if valid {
        Ok(())
    } else {
        Err(StoreError::Board(
            "machine question refused: redaction changed its identity or terms".into(),
        ))
    }
}

impl Store {
    /// Every write path checks a reserved machine question: only yard's own
    /// command files one, unchanged, and only the owner's own answer counts.
    pub(super) fn check_machine_ask(&self, new: &NewPost) -> Result<(), StoreError> {
        let refuse = |why: &str| {
            Err(StoreError::Board(format!(
                "machine question refused: {why}"
            )))
        };
        if new.kind == PostKind::Answer
            && let Some(id) = new.reply_to
            && let Ok(root) = self.topic_root(id)
            && machine_question(&root.body)
            && new.sender == OWNER
            && self.caller.as_deref().is_some_and(|caller| caller != OWNER)
        {
            return refuse("it needs the owner's own answer");
        }
        if new.kind != PostKind::Question || !machine_question(&new.body) {
            return Ok(());
        }
        if self.caller.is_some() || !self.routing.roles.contains(&new.sender) {
            return refuse("only `yard host rent` and `yard host delete` file one");
        }
        if new.addressee.as_deref() != Some(OWNER) || new.reply_to.is_some() {
            return refuse("it is a new question to the owner");
        }
        if let Some(ask) = DeleteAsk::from_body(&new.body) {
            if !self
                .rented_machine(ask.machine)?
                .is_some_and(|machine| !machine.gone && machine.host == ask.host)
            {
                return refuse("the machine does not belong to that host");
            }
        } else if RentAsk::from_body(&new.body).is_none() {
            return refuse("its words and fields must be the ones yard wrote");
        }
        Ok(())
    }

    /// The open question for `item` about `host`, if there is one.
    pub fn open_machine_ask(&self, item: KeepItem, host: &str) -> Result<Option<i64>, StoreError> {
        let topic = match item {
            KeepItem::Spend => RENT,
            KeepItem::Deletion => DELETE,
            _ => return Ok(None),
        };
        // Filed only through `check_machine_ask`, so the field is exact.
        let mut stmt = self.conn.prepare(
            "SELECT p.id FROM posts p JOIN topic_last l ON l.root = p.id
                 WHERE p.kind = 'question' AND l.closed_id IS NULL
                   AND CASE WHEN json_valid(p.body)
                       THEN json_extract(p.body, '$.topic') = ?1
                         AND EXISTS (SELECT 1 FROM json_each(p.body, '$.context') c
                                     WHERE c.value = ?2)
                       ELSE 0 END
                 ORDER BY p.id DESC",
        )?;
        let asked = stmt
            .query_map([topic, &format!("Host: {host}")], |row| row.get(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        // A question asked inside its thread can hold the thread of one that
        // ended open, so each is read by its own state.
        for id in asked {
            let topic = self.topic(id)?;
            if topic.question_state(&topic.root) == QuestionState::Open {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Whether the owner chose this very question's yes, and it asks for `item`.
    /// An answer to a question asked inside its thread is not one to it.
    pub(super) fn machine_ask_approved(
        &self,
        question: &Post,
        item: KeepItem,
    ) -> Result<bool, StoreError> {
        if question.kind != PostKind::Question || asks_for(&question.body) != Some(item) {
            return Ok(false);
        }
        let yes = match item {
            KeepItem::Spend => RENT_YES,
            _ => DELETE_YES,
        };
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM posts a WHERE a.topic = ?1 AND a.kind = 'answer'
             AND a.sender = 'owner' AND a.body = ?2 AND NOT EXISTS (
                 SELECT 1 FROM posts i WHERE i.id = a.reply_to AND i.kind = 'question'
                   AND i.topic IS NOT NULL))",
            rusqlite::params![question.id, yes],
            |row| row.get(0),
        )?)
    }

    /// Called inside the answer's transaction: a yes writes what it covers on
    /// the machine's row. A no, or any other words, writes nothing. An error
    /// undoes the answer, so a yes is never kept without its record.
    pub(super) fn machine_ask_handoff(&self, post: &Post) -> Result<(), StoreError> {
        if post.kind != PostKind::Answer
            || post.sender != OWNER
            || ![RENT_YES, DELETE_YES].contains(&post.body.as_str())
        {
            return Ok(());
        }
        let Some(question) = self.question_replied(post)? else {
            return Ok(());
        };
        let root = question.id;
        if let Some(ask) = RentAsk::from_body(&question.body)
            && self.approves(AnswerSubject::Topic(root), KeepItem::Spend)?
        {
            if ask.host == "[host]" {
                return Err(StoreError::Board(
                    "machine question refused: its host was masked; ask again".into(),
                ));
            }
            return self.record_rent_yes(root, ask);
        }
        if let Some(ask) = DeleteAsk::from_body(&question.body)
            && self.approves(AnswerSubject::Topic(root), KeepItem::Deletion)?
            && let Some(mut machine) = self.rented_machine(ask.machine)?
            && !machine.gone
        {
            if machine.host != ask.host {
                return Err(StoreError::Board(
                    "machine question refused: its host does not match the machine; ask again"
                        .into(),
                ));
            }
            machine.wanted = DELETED.into();
            machine.why = format!("the owner's yes to P-{root}");
            self.update_rented_machine(&machine)?;
        }
        Ok(())
    }

    fn record_rent_yes(&self, root: i64, ask: RentAsk) -> Result<(), StoreError> {
        let live = self.live_rented_machine(&ask.host)?;
        if let Some(live) = &live
            && (live.wanted == DELETED || live.service != ask.service)
        {
            return Err(StoreError::Board(format!(
                "{} still has a machine that is being deleted or is another service's; \
                 answer again once it is gone",
                ask.host
            )));
        }
        let mut machine = live.unwrap_or_else(|| RentedMachine {
            id: 0,
            label: format!("yard-{}", ask.host),
            host: ask.host,
            service: ask.service,
            service_id: None,
            wanted: UP.into(),
            why: format!("the owner's yes to P-{root}"),
            setup_step: None,
            leaving_step: None,
            question: String::new(),
            size: String::new(),
            hourly_price: 0.0,
            storage_price: 0.0,
            plan: String::new(),
            monthly_limit: 0.0,
            gone: false,
        });
        machine.question = format!("P-{root}");
        machine.size = ask.size;
        machine.hourly_price = ask.hourly_price;
        machine.storage_price = ask.storage_price;
        machine.plan = ask.plan;
        machine.monthly_limit = ask.monthly_limit;
        if machine.id == 0 {
            self.create_rented_machine(&machine)?;
            return Ok(());
        }
        self.update_machine_yes(&machine)
    }
}
