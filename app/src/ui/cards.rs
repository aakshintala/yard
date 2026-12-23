//! The cards a thread draws under a post, as the page does (app.md, ticket 7): a question's card
//! (console-api.md, Amendment 20) and a role's form card (console-cards.md, version 1). Each
//! answers from its own controls; a card the app cannot
//! draw shows its text form, and the reply box answers it.
//! Here: what the owner has done to a card and not sent, and sending its answer. Edit it when
//! what a card keeps or sends changes; how a card looks is `cards/draw.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{El, TextEdit, Tx};
use rune_kit::{
    DateField, DateFieldState, DateTimeField, DateTimeFieldState, DateTimeValue, DateValue, Kit,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::thread::{find, find_uid, refresh};
use super::{Screen, State};
use crate::client::picture::WriteError;
use crate::client::thread::{self as client, Field, FormCard, Post, Question, QuestionOption};

mod draw;
pub use draw::question;

/// What the owner has done to a thread's cards and not sent.
#[derive(Default)]
pub struct Cards {
    /// The option picked on the question the owner owes: its card offers Send answer.
    pub pick: Option<(u64, String)>,
    /// Answered questions unfolded with Show.
    unfolded: HashSet<u64>,
    /// Each live form card's controls, from its starting values.
    forms: HashMap<u64, Form>,
    /// Each question card's own note, opened with its Add a note, by post: the note its Send
    /// answer sends with the option (t-1166).
    notes: HashMap<u64, TextEdit>,
    /// An answer of a card is out.
    pub sending: bool,
    /// Why a card's answer was not taken, by its post.
    errors: HashMap<u64, String>,
    /// Cards whose answer got no reply: the console may have it, and the next read says. Each
    /// holds what the answer sent besides its option, to clear from the reply box once the read
    /// shows it was taken.
    unsure: HashMap<u64, Submitted>,
}

/// What an option answer sent besides the option: the card's note, and the files uploaded for
/// it from the reply box. `draft` is the reply box's draft to clear once the answer is shown
/// taken; an answer no longer sends the draft (t-1166), so it is empty, but a copy kept by an
/// older build may hold one.
#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Submitted {
    pub draft: String,
    pub note: String,
    pub files: Vec<u64>,
    /// The device's clock when it was sent, in milliseconds.
    pub at: i64,
}

impl Submitted {
    /// Whether `p`, the post that answered the question, is the answer that was sent.
    fn made(&self, p: &Post) -> bool {
        let mut files: Vec<u64> = p.files.iter().map(|f| f.id).collect();
        let mut mine = self.files.clone();
        files.sort_unstable();
        mine.sort_unstable();
        p.sender == "owner" && p.at >= self.at && p.text.contains(&self.note) && files == mine
    }

    fn carries(&self) -> bool {
        !self.draft.is_empty() || !self.files.is_empty()
    }
}

impl Cards {
    /// Starts the controls of each form card that waits for an answer and has none yet.
    pub fn start(&mut self, thread: &client::Thread) {
        for p in &thread.posts {
            if p.answered.is_none()
                && !self.forms.contains_key(&p.id)
                && let Some(card) = p.form().and_then(FormCard::of)
            {
                self.forms.insert(p.id, Form::start(&card, &card.values));
            }
        }
    }
}

impl Cards {
    /// The answers that got no reply, to keep with the app's settings: leaving the thread or the
    /// app must not forget what they sent before a read says whether they were taken.
    pub fn unsure_answers(&self) -> Vec<(u64, Submitted)> {
        self.unsure.iter().map(|(p, s)| (*p, s.clone())).collect()
    }

    /// The question cards' open notes, to keep with the app's settings: leaving the thread or
    /// the app must not lose a note not yet sent (t-1166).
    pub fn kept_notes(&self) -> Vec<(u64, String)> {
        let mut out: Vec<(u64, String)> = self
            .notes
            .iter()
            .map(|(p, e)| (*p, e.text.clone()))
            .collect();
        out.sort_unstable();
        out
    }

    /// The note `post`'s card sends with its option: empty when none is written.
    pub fn note(&self, post: u64) -> String {
        self.notes
            .get(&post)
            .map(|e| e.text.trim().to_owned())
            .unwrap_or_default()
    }

    /// Cards with the answers that got no reply, and the notes open, when the thread was last
    /// open.
    pub fn restored(unsure: Vec<(u64, Submitted)>, notes: Vec<(u64, String)>) -> Self {
        Cards {
            unsure: unsure.into_iter().collect(),
            notes: notes
                .into_iter()
                .map(|(p, n)| (p, TextEdit::new(n)))
                .collect(),
            ..Cards::default()
        }
    }

    /// An answer to `post` is about to go: what an earlier one left under it is stale.
    pub fn begin(&mut self, post: u64) {
        self.errors.remove(&post);
        self.unsure.remove(&post);
    }

    /// A read landed: what the thread now says settles what the owner had open. A card that is
    /// no longer waiting for the owner (answered here or by another client, expired, or its
    /// thread closed) loses its pick, its note and its error, and an answer that got no reply is known
    /// not to have been taken when its card still waits. Gives what the answers the read shows
    /// taken had sent besides their option: the reply box is done with it.
    pub fn settle(&mut self, thread: &client::Thread) -> Vec<Submitted> {
        let waits = |post: u64| {
            thread.state == "open"
                && thread
                    .posts
                    .iter()
                    .any(|p| p.id == post && p.answered.is_none())
        };
        if self.pick.as_ref().is_some_and(|(post, _)| !waits(*post)) {
            self.pick = None;
        }
        self.errors.retain(|post, _| waits(*post));
        self.notes.retain(|post, _| waits(*post));
        let mut taken = Vec::new();
        for (post, sent) in std::mem::take(&mut self.unsure) {
            if waits(post) {
                self.errors.insert(post, WriteError::NoAnswer.line());
                continue;
            }
            let answer = thread
                .posts
                .iter()
                .find(|p| p.id == post)
                .and_then(|p| p.answered)
                .and_then(|a| thread.posts.iter().find(|p| p.id == a));
            if sent.carries() && answer.is_some_and(|a| sent.made(a)) {
                taken.push(sent);
            }
        }
        taken
    }
}

/// A form card's values as the controls hold them: text boxes in `edits`, a date with no time in
/// `dates` and one with a time in `moments` (Rune's date pickers), the rest in `values`.
struct Form {
    edits: HashMap<String, TextEdit>,
    dates: HashMap<String, DateFieldState>,
    moments: HashMap<String, DateTimeFieldState>,
    /// Each date's label, for its calendar drawn over the window.
    labels: HashMap<String, String>,
    values: Map<String, Value>,
}

impl Form {
    fn start(card: &FormCard, values: &Map<String, Value>) -> Form {
        let mut form = Form {
            edits: HashMap::new(),
            dates: HashMap::new(),
            moments: HashMap::new(),
            labels: HashMap::new(),
            values: Map::new(),
        };
        for f in &card.fields {
            let Some((key, _)) = f.named() else { continue };
            let v = values.get(key).cloned().unwrap_or(Value::Null);
            if let Field::Date { time, label, .. } = f {
                form.labels.insert(key.to_owned(), label.clone());
                // A start that is not a day (and minute) on the calendar starts the picker empty.
                let start = v.as_str();
                if *time {
                    let at = start.and_then(DateTimeValue::parse);
                    form.moments
                        .insert(key.to_owned(), DateTimeFieldState::new(at));
                } else {
                    let day = start.and_then(DateValue::parse);
                    form.dates.insert(key.to_owned(), DateFieldState::new(day));
                }
                continue;
            }
            let boxed = match f {
                Field::Text { .. } => Some(v.as_str().unwrap_or("").to_owned()),
                Field::Number {
                    min: Some(_),
                    max: Some(_),
                    ..
                } => None,
                Field::Number { .. } => Some(if v.is_null() {
                    String::new()
                } else {
                    v.to_string()
                }),
                _ => None,
            };
            match boxed {
                Some(s) => drop(form.edits.insert(key.to_owned(), TextEdit::new(s))),
                None => drop(form.values.insert(key.to_owned(), v)),
            }
        }
        form
    }

    fn value(&self, key: &str) -> Value {
        if let Some(d) = self.dates.get(key) {
            return Value::String(d.value().map(|d| d.to_string()).unwrap_or_default());
        }
        if let Some(d) = self.moments.get(key) {
            // `YYYY-MM-DDTHH:MM`: Rune's own text adds the seconds the card has no field for.
            let at = d.value().map(|d| {
                format!(
                    "{}T{:02}:{:02}",
                    d.date(),
                    d.time().hour(),
                    d.time().minute()
                )
            });
            return Value::String(at.unwrap_or_default());
        }
        match self.edits.get(key) {
            Some(e) => Value::String(e.text.clone()),
            None => self.values.get(key).cloned().unwrap_or(Value::Null),
        }
    }

    /// The values to send, or the line that says which field is wrong.
    fn read(&self, card: &FormCard) -> Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for f in &card.fields {
            let Some((key, label)) = f.named() else {
                continue;
            };
            let v = match f {
                Field::Number {
                    min: Some(_),
                    max: Some(_),
                    ..
                } => self.value(key),
                Field::Number { min, max, .. } => {
                    let typed = self.value(key);
                    let typed = typed.as_str().unwrap_or("").trim();
                    let n = match typed.parse::<f64>() {
                        Ok(n) if n.is_finite() => n,
                        _ => return Err(format!("{label}: write a number")),
                    };
                    if let Some(min) = min.filter(|m| n < *m) {
                        return Err(format!(
                            "{label}: write a number of at least {}",
                            number(min)
                        ));
                    }
                    if let Some(max) = max.filter(|m| n > *m) {
                        return Err(format!(
                            "{label}: write a number of at most {}",
                            number(max)
                        ));
                    }
                    number(n)
                }
                Field::Date { time, min, max, .. } => {
                    let typed = self.value(key).as_str().unwrap_or("").trim().to_owned();
                    if !is_date(&typed, *time) {
                        let form = if *time {
                            "YYYY-MM-DDTHH:MM"
                        } else {
                            "YYYY-MM-DD"
                        };
                        return Err(format!("{label}: write it as {form}"));
                    }
                    // `YYYY-MM-DD…` orders as text; a bound with no time covers its whole day.
                    let before = |bound: &str| typed[..typed.len().min(bound.len())] < *bound;
                    if let Some(min) = min.as_deref().map(str::trim).filter(|m| before(m)) {
                        return Err(format!("{label}: write a date of {min} or after"));
                    }
                    let after = |bound: &str| typed[..typed.len().min(bound.len())] > *bound;
                    if let Some(max) = max.as_deref().map(str::trim).filter(|m| after(m)) {
                        return Err(format!("{label}: write a date of {max} or before"));
                    }
                    Value::String(typed)
                }
                _ => self.value(key),
            };
            out.insert(key.to_owned(), v);
        }
        Ok(out)
    }
}

/// A number as JSON: whole numbers without a fraction.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

/// Whether `s` is a real day as `YYYY-MM-DD`, or a real day and minute as `YYYY-MM-DDTHH:MM`
/// with `time`.
fn is_date(s: &str, time: bool) -> bool {
    let shape = if time {
        "dddd-dd-ddTdd:dd"
    } else {
        "dddd-dd-dd"
    };
    let fits = s.len() == shape.len()
        && s.bytes().zip(shape.bytes()).all(|(c, m)| match m {
            b'd' => c.is_ascii_digit(),
            _ => c == m,
        });
    if !fits {
        return false;
    }
    let part = |from: usize| s[from..from + 2].parse::<u32>().unwrap_or(u32::MAX);
    let year = s[..4].parse::<u32>().unwrap_or(0);
    let (month, day) = (part(5), part(8));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day) && (!time || (part(11) < 24 && part(14) < 60))
}

/// The cards of thread `id`, in its open screen.
fn cards(st: &mut State, id: u64) -> Option<&mut Cards> {
    find(st, id).map(|t| &mut t.cards)
}

/// The text box of a form field in thread `id`, by its key. A spare one when the thread or the card has gone under an edit.
fn edit<'a>(st: &'a mut State, id: u64, post: u64, key: &str) -> &'a mut TextEdit {
    let State {
        screens,
        spare,
        nav,
        ..
    } = st;
    screens
        .iter_mut()
        .filter(|(i, _)| nav.entries().contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if t.id == id => t.cards.forms.get_mut(&post)?.edits.get_mut(key),
            _ => None,
        })
        .unwrap_or(spare)
}

/// The text box of question card `post`'s note in thread `id`, or a spare one when the thread
/// or the note has gone under an edit.
fn note_edit(st: &mut State, id: u64, post: u64) -> &mut TextEdit {
    let State {
        screens,
        spare,
        nav,
        ..
    } = st;
    screens
        .iter_mut()
        .filter(|(i, _)| nav.entries().contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if t.id == id => t.cards.notes.get_mut(&post),
            _ => None,
        })
        .unwrap_or(spare)
}

/// [`note_edit`] for a text box, which wants a closure over any borrow of the state.
fn note_edits(id: u64, post: u64) -> impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static {
    move |st| note_edit(st, id, post)
}

/// Add a note on question card `post` of thread `id`: opens the card's note, kept from then
/// on, and puts the cursor in it (on iPhone the keyboard comes up with it).
fn open_note(st: &mut State, tx: &mut Tx, id: u64, post: u64) {
    if let Some(c) = cards(st, id) {
        c.notes.entry(post).or_default();
    }
    super::thread::keep_notes(st, id);
    tx.focus(format!("note-{post}"), true);
}

/// [`edit`] for a text box, which wants a closure over any borrow of the state.
fn edits(
    id: u64,
    post: u64,
    key: String,
) -> impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static {
    move |st| edit(st, id, post, &key)
}

/// The date picker of a form field in thread `id`, by its key; a spare one when the thread or
/// the card has gone under an edit.
fn date(
    id: u64,
    post: u64,
    key: String,
) -> impl for<'a> Fn(&'a mut State) -> &'a mut DateFieldState + 'static {
    move |st| {
        let State {
            screens,
            spare_date,
            nav,
            ..
        } = st;
        screens
            .iter_mut()
            .filter(|(i, _)| nav.entries().contains(i))
            .find_map(|(_, s)| match s {
                Screen::Thread(t) if t.id == id => {
                    t.cards.forms.get_mut(&post)?.dates.get_mut(&key)
                }
                _ => None,
            })
            .unwrap_or(spare_date)
    }
}

/// The date-and-time picker of a form field, as `date` finds a day's.
fn moment(
    id: u64,
    post: u64,
    key: String,
) -> impl for<'a> Fn(&'a mut State) -> &'a mut DateTimeFieldState + 'static {
    move |st| {
        let State {
            screens,
            spare_moment,
            nav,
            ..
        } = st;
        screens
            .iter_mut()
            .filter(|(i, _)| nav.entries().contains(i))
            .find_map(|(_, s)| match s {
                Screen::Thread(t) if t.id == id => {
                    t.cards.forms.get_mut(&post)?.moments.get_mut(&key)
                }
                _ => None,
            })
            .unwrap_or(spare_moment)
    }
}

/// A form card's date picker, as `field` draws it and `layer` draws its open calendar again.
fn date_field(
    d: &DateFieldState,
    label: &str,
    on: bool,
    id: u64,
    post: u64,
    key: &str,
) -> DateField {
    DateField::new(d)
        .key(format!("date-{post}-{key}"))
        .label(label)
        .read_only(!on)
        .on_edit(date(id, post, key.to_owned()))
}

/// A form card's date-and-time picker, drawn as `date_field` is; its calendar keeps the time.
fn moment_field(
    d: &DateTimeFieldState,
    label: &str,
    on: bool,
    id: u64,
    post: u64,
    key: &str,
) -> DateTimeField {
    DateTimeField::new(d)
        .key(format!("date-{post}-{key}"))
        .label(label)
        .read_only(!on)
        .on_edit(moment(id, post, key.to_owned()))
}

/// The open calendar of a form card's date picker, over the window: the card draws the field in
/// its thread, and Rune anchors the calendar to it by its key.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let open = st
        .screens
        .iter()
        .filter(|(i, _)| st.nav.entries().contains(i))
        .filter_map(|(_, s)| match s {
            Screen::Thread(t) if !t.cards.sending => Some(t),
            _ => None,
        });
    for t in open {
        for (post, form) in &t.cards.forms {
            for (key, d) in form.dates.iter().filter(|(_, d)| d.is_picker_open()) {
                let label = form.labels.get(key).map_or(key.as_str(), String::as_str);
                drop(date_field(d, label, true, t.id, *post, key).build(k, layer));
            }
            for (key, d) in form.moments.iter().filter(|(_, d)| d.is_picker_open()) {
                let label = form.labels.get(key).map_or(key.as_str(), String::as_str);
                drop(moment_field(d, label, true, t.id, *post, key).build_with_picker(k, layer));
            }
        }
    }
}

fn set_value(st: &mut State, id: u64, post: u64, key: &str, v: Value) {
    if let Some(form) = cards(st, id).and_then(|c| c.forms.get_mut(&post)) {
        form.values.insert(key.to_owned(), v);
    }
}

fn value_of(st: &mut State, id: u64, post: u64, key: &str) -> Value {
    cards(st, id)
        .and_then(|c| c.forms.get(&post))
        .map_or(Value::Null, |f| f.value(key))
}

/// What a card's answer writes, and what it does to the card once the console has it. Each
/// runs again, unchanged, when the owner signs in after a 401 `sign_in`.
type Work = Arc<dyn Fn(&dyn crate::client::Fetch) -> Result<(), WriteError> + Send + Sync>;
type Done = Arc<dyn Fn(&mut State, &mut Tx) + Send + Sync>;

/// Sends what `work` writes for a card of thread `id`, and reads the thread again once it is
/// taken. `done` runs on the answer before that, with the thread's cards. A 401 `sign_in` opens
/// the sign-in sheet, and once the owner has signed in the same write goes once more
/// (app.md, Sign-in).
fn answer(st: &mut State, id: u64, post: u64, work: Work, done: Done) {
    answer_as(st, id, post, work, done, false);
}

/// [`answer`]; `again` when it is the one sent by itself after sign-in, which is not sent a
/// third time.
fn answer_as(st: &mut State, id: u64, post: u64, work: Work, done: Done, again: bool) {
    let Some(t) = find(st, id) else { return };
    if t.cards.sending {
        return;
    }
    t.cards.sending = true;
    t.cards.begin(post);
    let uid = t.uid();
    let (sent, kept, then) = (Arc::clone(&work), Arc::clone(&work), Arc::clone(&done));
    let started = super::run(
        st,
        move |fetch| sent(fetch),
        move |st, answer, tx| {
            let Some(t) = find_uid(st, id, uid) else {
                return;
            };
            t.cards.sending = false;
            match answer {
                Ok(()) => {
                    done(st, tx);
                    refresh(st, id);
                }
                Err(WriteError::NoAnswer) => unsure(st, id, post, Submitted::default()),
                Err(WriteError::SignIn) if !again => {
                    let retry: super::signin::Again = Box::new(move |st, signed| {
                        if signed {
                            answer_as(st, id, post, kept, then, true);
                        } else if let Some(t) = find_uid(st, id, uid) {
                            t.cards.errors.insert(post, WriteError::SignIn.line());
                        }
                    });
                    super::signin::refused(st, retry);
                }
                Err(e) => drop(t.cards.errors.insert(post, e.line())),
            }
        },
    );
    if !started && let Some(c) = cards(st, id) {
        c.sending = false;
        c.errors.insert(post, WriteError::NoAnswer.line());
    }
}

/// An answer to `post` of thread `id` got no reply: the console may have taken it, so the card
/// says it is checking and the thread is read again; that read settles the line, and clears
/// from the reply box what `sent` carried when it shows the answer was taken.
pub fn unsure(st: &mut State, id: u64, post: u64, sent: Submitted) {
    if let Some(c) = cards(st, id) {
        c.sending = false;
        c.unsure.insert(post, sent);
        c.errors.insert(
            post,
            "Yard did not answer. Checking whether it took this".into(),
        );
    }
    super::thread::keep_unsure_answers(st, id);
    refresh(st, id);
}

/// An answer to `post` of thread `id` was refused: the card says why.
pub fn refused(st: &mut State, id: u64, post: u64, line: String) {
    if let Some(c) = cards(st, id) {
        c.errors.insert(post, line);
    }
}

fn press_button(st: &mut State, id: u64, post: u64, source: String) {
    let Some(t) = find(st, id) else { return };
    let card = match &t.read {
        super::thread::Read::Ready(th) => th
            .posts
            .iter()
            .find(|p| p.id == post)
            .and_then(|p| p.form())
            .and_then(FormCard::of),
        _ => None,
    };
    let Some((card, form)) = card.zip(t.cards.forms.get(&post)) else {
        return;
    };
    let values = match form.read(&card) {
        Ok(v) => v,
        Err(line) => {
            t.cards.errors.insert(post, line);
            return;
        }
    };
    let origin = t.origin.clone();
    let passkey = Arc::clone(&st.passkey);
    let work: Work = Arc::new(move |fetch| {
        client::answer_card(fetch, &*passkey, &origin, post, &source, &values)
    });
    answer(
        st,
        id,
        post,
        work,
        Arc::new(move |st, _| {
            if let Some(c) = cards(st, id) {
                c.forms.remove(&post);
            }
        }),
    );
}

fn flip(
    set: impl Fn(&mut Cards) -> &mut HashSet<u64> + 'static,
    id: u64,
    post: u64,
) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(c) = cards(st, id) {
            let open = set(c);
            if !open.remove(&post) {
                open.insert(post);
            }
        }
    }
}

/// A question's answer: its post, the option it chose when its text starts "<key>." or
/// "<key>,", and what it says after that (and after the option's label on the "<key>." line),
/// which shows as a note. An answer in words matches no option (the page's `answerOf`).
pub struct Answer<'a> {
    pub post: &'a Post,
    pub opt: Option<&'a QuestionOption>,
    pub note: String,
}

pub fn answer_of<'a>(p: &Post, q: &'a Question, posts: &'a [Post]) -> Option<Answer<'a>> {
    let ans = posts.iter().find(|x| Some(x.id) == p.answered)?;
    let words = ans.text.trim_start();
    let mut opts: Vec<&QuestionOption> = q.options.iter().collect();
    opts.sort_by_key(|o| std::cmp::Reverse(o.key.len()));
    for o in opts {
        let Some(after) = words
            .strip_prefix(o.key.as_str())
            .filter(|_| !o.key.is_empty())
        else {
            continue;
        };
        let after = after.trim_start();
        let (mark, rest) = match after.chars().next() {
            Some(m @ ('.' | ',')) => (m, after[1..].trim_start_matches([' ', '\t'])),
            _ => continue,
        };
        let first = rest.split('\n').next().unwrap_or("");
        let rest = if mark == '.' && first.trim() == o.label.trim() {
            &rest[first.len()..]
        } else {
            rest
        };
        return Some(Answer {
            post: ans,
            opt: Some(o),
            note: rest.trim().to_owned(),
        });
    }
    Some(Answer {
        post: ans,
        opt: None,
        note: String::new(),
    })
}

/// The answer posts the window does not draw: each matched an option of a question in the
/// window, and shows on its card. An answer whose question is above the window shows as a post.
pub fn folded(thread: &client::Thread, shown: &[Post]) -> HashSet<u64> {
    shown
        .iter()
        .filter_map(|p| answer_of(p, p.question.as_ref()?, &thread.posts))
        .filter(|a| a.opt.is_some())
        .map(|a| a.post.id)
        .collect()
}

/// The question the owner owes: the latest unanswered one to the owner in an open thread.
pub fn owed(thread: &client::Thread) -> Option<u64> {
    if thread.state != "open" || !thread.owes.iter().any(|o| o == "owner") {
        return None;
    }
    thread
        .posts
        .iter()
        .rev()
        .find(|p| {
            p.question.is_some()
                && p.answered.is_none()
                && p.to.as_deref() == Some("owner")
                && p.sender != "owner"
        })
        .map(|p| p.id)
}

#[cfg(test)]
mod tests;
