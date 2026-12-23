//! The cards a thread draws under a post, as the page does (app.md, ticket 7): a question's card
//! (console-api.md, Amendment 20) and a role's form card (console-cards.md, version 1). Each
//! answers from its own controls; a card the app cannot
//! draw shows its text form, and the reply box answers it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{El, TextEdit, Tx, col, el, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{
    Button, ButtonVariant, Checkbox, DateField, DateFieldState, DateTimeField, DateTimeFieldState,
    DateTimeValue, DateValue, Kit, Markdown, RadioGroup, RadioItem, Slider, TextArea, TextInput,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::thread::{Thread, find, find_uid, refresh};
use super::{Screen, State, home};
use crate::client::picture::WriteError;
use crate::client::thread::{self as client, Field, FormCard, Post, Question, QuestionOption};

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

fn md(words: &str, key: String, k: &Kit) -> El {
    let m = Markdown::new(words)
        .html_as_text(true)
        .wrap_anywhere(true)
        .missing_image(MissingImage::AltText)
        .selectable(true)
        .on_link_tx(|_: &mut State, url: &str, tx: &mut Tx| {
            let _ = tx.open_url(url);
        })
        .build(k);
    let m = crate::ui::theme::select_tree(m, k);
    el().key(key).w_full().min_w(0.0).child(m)
}

fn line(words: impl Into<String>, k: &Kit) -> El {
    text(words.into())
        .font(k.ty.ui)
        .color(k.c.text_base)
        .wrap()
        .w_full()
}

fn small(words: impl Into<String>, k: &Kit) -> El {
    text(words.into())
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
        .w_full()
}

fn ghost(label: &str, key: String, k: &Kit, f: impl Fn(&mut State) + 'static) -> El {
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .on_press(f)
        .build(k)
        .key(key)
}

/// The frame a card sits in: edged, and in yellow while it waits for the owner.
fn frame(key: String, waits: bool, k: &Kit) -> El {
    col()
        .key(key)
        .w_full()
        .min_w(0.0)
        .gap(8.0)
        .padding(12.0)
        .radius(8.0)
        .border(
            1.0,
            if waits {
                k.c.warning.fg
            } else {
                k.c.border_muted
            },
        )
}

fn error_line(t: &Thread, post: u64, k: &Kit) -> Option<El> {
    t.cards.errors.get(&post).map(|e| {
        text(e.clone())
            .font(k.ty.small)
            .color(k.c.danger.fg)
            .wrap()
            .key(format!("card-error-{post}"))
    })
}

/// The answer's writer, as the card names them.
fn whose(p: &Post) -> String {
    if p.sender == "owner" {
        "Your answer".into()
    } else {
        format!("{}'s answer", home::name(&p.sender))
    }
}

/// One option: its key in a small filled square and its label as a heading; under it, inset,
/// the recommendation when it is the recommended one, then its prose.
fn option(p: &Post, q: &Question, o: &QuestionOption, a: Option<&Answer>, k: &Kit) -> El {
    let chosen = a.and_then(|a| a.opt).is_some_and(|c| c.key == o.key);
    let mut head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            el().w(20.0)
                .h(20.0)
                .radius(4.0)
                .fill(k.c.text_base)
                .center()
                .child(
                    text(o.key.clone())
                        .font(k.ty.small_medium)
                        .color(k.c.bg_base),
                ),
        )
        .child(
            text(o.label.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
    if let (true, Some(a)) = (chosen, a) {
        head = head.child(text(whose(a.post)).font(k.ty.small).color(k.c.success.fg));
    }
    let mut body = col().w_full().min_w(0.0).pl(28.0).gap(4.0);
    if o.recommended {
        let rec = q.recommendation.as_deref().unwrap_or("").trim_start();
        let rec = rec
            .strip_prefix(&format!("{}.", o.key))
            .unwrap_or(rec)
            .trim_start();
        body = body.child(
            text(format!("{} recommends this.", home::name(&p.sender)))
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap(),
        );
        if !rec.is_empty() {
            body = body.child(md(rec, format!("rec-{}", p.id), k));
        }
    }
    let paras = if o.body.is_empty() {
        o.pros.iter().chain(&o.against).collect::<Vec<_>>()
    } else {
        o.body.iter().collect()
    };
    for (i, para) in paras.into_iter().enumerate() {
        body = body.child(md(para, format!("opt-{}-{}-{i}", p.id, o.key), k));
    }
    col()
        .key(format!("option-{}-{}", p.id, o.key))
        .w_full()
        .gap(4.0)
        .child(head)
        .child(body)
}

/// A question's card, in place of its post's text: the question in bold, the context, each
/// option, then the answer buttons while the owner owes it. Answered, it folds to one row: a
/// tick (the owner's answer's receipt tick), the question, the option chosen, and Show. A form
/// card on it draws under it.
pub fn question(t: &Thread, thread: &client::Thread, p: &Post, q: &Question, k: &Kit) -> El {
    let id = t.id;
    let a = answer_of(p, q, &thread.posts);
    let answered = p.answered.is_some();
    let form = p.form();
    let to_owner = p.to.as_deref() == Some("owner");
    let note = a
        .as_ref()
        .filter(|a| !a.note.is_empty())
        .map(|a| md(&a.note, format!("qnote-{}", p.id), k));
    if answered && form.is_none() && !t.cards.unfolded.contains(&p.id) {
        // The owner's own answer is folded into the card, so its receipt tick stands here in
        // place of the plain check (app.md, How the app draws cards).
        let tick = match a.as_ref().map(|a| a.post) {
            Some(x) if x.sender == "owner" => super::thread::tick_mark(t, x, k),
            _ => rune::icon(&super::icons::CHECK, super::icons::GLYPH)
                .color(k.c.success.fg)
                .role("image")
                .label("Answered"),
        };
        let mut head = row().w_full().gap(8.0).center_y().child(tick).child(
            text(p.text.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
        if let Some(o) = a.as_ref().and_then(|a| a.opt) {
            head = head.child(
                el().px(8.0)
                    .py(2.0)
                    .radius(10.0)
                    .fill(k.c.success.bg)
                    .min_w(0.0)
                    .shrink()
                    .child(
                        text(format!("{}. {}", o.key, o.label))
                            .font(k.ty.small)
                            .color(k.c.success.fg)
                            .wrap()
                            .min_w(0.0),
                    )
                    .key(format!("chip-{}", p.id)),
            );
        }
        head = head.child(ghost(
            "Show",
            format!("unfold-{}", p.id),
            k,
            flip(|c| &mut c.unfolded, id, p.id),
        ));
        let mut out = frame(format!("question-{}", p.id), false, k).child(head);
        if let Some(note) = note {
            out = out.child(note);
        }
        return out;
    }
    let ans = a.as_ref().map(|a| a.post);
    // A withdrawal or dismissal settled the thread with no answer: its clearing line is on the
    // thread, so the card shows it though the event is outside the loaded posts.
    let withdrawn = thread
        .resolution
        .as_deref()
        .filter(|_| !answered && thread.state != "open");
    let label = match ans {
        Some(x) if x.sender == "owner" => format!("You answered {}", super::when(x.at)),
        Some(x) => format!("{} answered {}", home::name(&x.sender), super::when(x.at)),
        None if answered => "Answered".into(),
        None if to_owner && withdrawn.is_some() => "Asked you".into(),
        None if to_owner => "Asks you".into(),
        None => format!(
            "Asked {}",
            p.to.as_deref().map_or("a role".into(), home::name)
        ),
    };
    let mut top = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(small(label, k).grow(1.0));
    if answered && form.is_none() {
        top = top.child(ghost(
            "Hide",
            format!("unfold-{}", p.id),
            k,
            flip(|c| &mut c.unfolded, id, p.id),
        ));
    }
    let latest = owed(thread) == Some(p.id);
    let mut out = frame(format!("question-{}", p.id), latest, k)
        .child(top)
        .child(
            text(p.text.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        );
    for (i, c) in q.context.iter().enumerate() {
        out = out.child(
            row()
                .w_full()
                .gap(6.0)
                .child(small("•", k).w(10.0))
                .child(md(c, format!("ctx-{}-{i}", p.id), k).grow(1.0)),
        );
    }
    for o in &q.options {
        out = out.child(option(p, q, o, a.as_ref(), k));
    }
    let rec = q.recommendation.as_deref().unwrap_or("").trim();
    if !q.options.iter().any(|o| o.recommended) && !rec.is_empty() {
        out = out.child(md(rec, format!("recw-{}", p.id), k));
    }
    if latest && form.is_none() {
        let mut picks = col().w_full().gap(6.0).role("group").label("Your answer");
        for o in &q.options {
            let on = t
                .cards
                .pick
                .as_ref()
                .is_some_and(|(post, key)| *post == p.id && *key == o.key);
            let (post, key) = (p.id, o.key.clone());
            // A row, not a Button: a long label wraps inside the column instead of running out of it.
            let words = format!("{}, {}", o.key, o.label);
            picks = picks.child(
                row()
                    .w_full()
                    .min_w(0.0)
                    .px(12.0)
                    .py(8.0)
                    .radius(6.0)
                    .fill(if on { k.c.text_base } else { k.c.bg_base })
                    .border(1.0, if on { k.c.text_base } else { k.c.border_muted })
                    .child(
                        text(words)
                            .font(k.ty.ui_medium)
                            .color(if on { k.c.bg_base } else { k.c.text_base })
                            .wrap()
                            .grow(1.0)
                            .min_w(0.0),
                    )
                    .role("button")
                    .on_press(move |st: &mut State| {
                        if let Some(c) = cards(st, id) {
                            c.pick = match &c.pick {
                                Some((p, k)) if *p == post && *k == key => None,
                                _ => Some((post, key.clone())),
                            };
                        }
                    })
                    .key(format!("pick-{}-{}", p.id, o.key))
                    .label(format!(
                        "{}, {}{}",
                        o.key,
                        o.label,
                        if on { ", chosen" } else { "" }
                    )),
            );
        }
        // The note is the card's own field, opened by Add a note under the choices and sent
        // with the option (`answer_of`); once open, Add a note is gone (t-1166). With an option
        // picked, the card's own Send answer sends it; the box's Send never does
        // (console-api.md, The question card).
        let field = t.cards.notes.get(&p.id).map(|edit| {
            let post = p.id;
            TextArea::new(edit)
                .selection_color(crate::ui::theme::selection(k))
                .label(format!("Note for {}", home::name(&p.sender)))
                .placeholder("Note")
                .auto_grow(1, 5)
                .width(None)
                .return_inserts_newline(true)
                .on_edit(note_edits(id, post))
                .on_change(move |st: &mut State, _: &mut Tx| super::thread::keep_notes(st, id))
                .build(k)
                .key(format!("note-{post}"))
        });
        let mut foot = row().w_full().gap(8.0).center_y().flex_wrap();
        let mut bare = true;
        if field.is_none() {
            bare = false;
            let post = p.id;
            foot = foot.child(
                Button::new("Add a note")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State, tx: &mut Tx| open_note(st, tx, id, post))
                    .build(k)
                    .key(format!("add-note-{post}")),
            );
        }
        if t.cards.pick.as_ref().is_some_and(|(post, _)| *post == p.id) {
            bare = false;
            foot = foot.child(el().grow(1.0)).child(
                Button::new("Send answer")
                    .disabled(t.sending || t.checking())
                    .on_press(move |st: &mut State, tx: &mut Tx| {
                        super::thread::send_answer(st, id, tx)
                    })
                    .build(k)
                    .key(format!("send-answer-{}", p.id)),
            );
        }
        out = out.child(picks);
        if let Some(field) = field {
            out = out.child(field);
        }
        if !bare {
            out = out.child(foot);
        }
    } else if let Some((a, o)) = a.as_ref().and_then(|a| Some((a, a.opt?))) {
        out = out.child(
            line(format!("{}: {}, {}", whose(a.post), o.key, o.label), k)
                .key(format!("answered-{}", p.id)),
        );
        if let Some(note) = note {
            out = out.child(note);
        }
    }
    if !answered && to_owner && thread.state != "open" {
        out = match withdrawn {
            Some(line) => out.child(small(line, k).key(format!("withdrawn-{}", p.id))),
            None => out.child(small("Not answered", k).key(format!("not-answered-{}", p.id))),
        };
    }
    // A withdrawn or dismissed card shows its resolution line in place of its form and buttons
    // (console-cards.md, a card's ending); an answered card keeps its read-only form.
    if let Some(card) = form.filter(|_| withdrawn.is_none()) {
        out = out.child(form_card(t, thread, p, card, k));
    }
    if let Some(e) = error_line(t, p.id, k) {
        out = out.child(e);
    }
    out
}

/// A form card: its fields top to bottom and its buttons. Answered, or in a closed thread, it
/// is read-only with the values sent and the button pressed named; one the app does not draw
/// shows its text form.
fn form_card(t: &Thread, thread: &client::Thread, p: &Post, card: &Value, k: &Kit) -> El {
    let Some(card) = FormCard::of(card) else {
        let mut out = col().key(format!("form-{}", p.id)).w_full().gap(6.0);
        if let Some(words) = &p.card_text {
            out = out.child(
                text(words.clone())
                    .font(k.ty.mono)
                    .color(k.c.text_base)
                    .wrap()
                    .w_full()
                    .key(format!("card-text-{}", p.id)),
            );
        }
        return out.child(
            small(
                "This card needs a newer Yard to draw it. Answer it in a reply.",
                k,
            )
            .key(format!("card-newer-{}", p.id)),
        );
    };
    let sent = p
        .answered
        .and_then(|a| thread.posts.iter().find(|x| x.id == a))
        .and_then(|a| a.card_answer.as_ref());
    let live = t
        .cards
        .forms
        .get(&p.id)
        .filter(|_| p.answered.is_none() && thread.state == "open");
    let shown;
    let form = match live {
        Some(f) => f,
        None => {
            shown = Form::start(&card, sent.map_or(&card.values, |s| &s.values));
            &shown
        }
    };
    let on = live.is_some() && !t.cards.sending;
    let (id, post) = (t.id, p.id);
    let mut out = col().key(format!("form-{post}")).w_full().gap(10.0);
    for f in &card.fields {
        out = out.child(field(f, form, on, id, post, k));
    }
    let mut buttons = row().w_full().gap(8.0).flex_wrap();
    for b in &card.buttons {
        let source = b.id.clone();
        let button = super::wrapping(b.label.clone(), k, |button| {
            let button = button.variant(if b.primary {
                ButtonVariant::Neutral
            } else {
                ButtonVariant::Outline
            });
            match on {
                true => button
                    .on_press(move |st: &mut State| press_button(st, id, post, source.clone())),
                false => button.disabled(true),
            }
        });
        buttons = buttons.child(button.key(format!("button-{post}-{}", b.id)));
    }
    out = out.child(buttons);
    if let Some(b) = sent.and_then(|s| card.buttons.iter().find(|b| b.id == s.source)) {
        out =
            out.child(line(format!("You pressed {}.", b.label), k).key(format!("pressed-{post}")));
    }
    out
}

/// One field of a form card, with the control its kind draws.
fn field(f: &Field, form: &Form, on: bool, id: u64, post: u64, k: &Kit) -> El {
    let Some((key, label)) = f.named() else {
        let Field::Note { text: words } = f else {
            unreachable!()
        };
        return line(words.clone(), k);
    };
    let fkey = format!("field-{post}-{key}");
    let boxed = |edit: &TextEdit, placeholder: &str| {
        TextInput::new(edit)
            .selection_color(crate::ui::theme::selection(k))
            .label(label)
            .placeholder(placeholder)
            .read_only(!on)
            .width(None)
            .on_edit(edits(id, post, key.to_owned()))
            .build(k)
    };
    let control = match f {
        Field::Note { .. } => unreachable!(),
        Field::Text { lines, .. } => {
            let edit = form.edits.get(key).cloned().unwrap_or_default();
            if lines.as_deref() == Some("many") {
                TextArea::new(&edit)
                    .selection_color(crate::ui::theme::selection(k))
                    .label(label)
                    .auto_grow(2, 8)
                    .width(None)
                    .read_only(!on)
                    .on_edit(edits(id, post, key.to_owned()))
                    .build(k)
            } else {
                boxed(&edit, "")
            }
        }
        Field::Number {
            min: Some(min),
            max: Some(max),
            step,
            ..
        } => {
            let v = form.value(key).as_f64().unwrap_or(*min);
            let key = key.to_owned();
            let mut s = Slider::new(fkey.clone(), v as f32)
                .range(*min as f32..=*max as f32)
                .label(label)
                .value_text(number(v).to_string())
                .fill();
            if let Some(step) = step {
                s = s.step(*step as f32);
            }
            if on {
                s = s.on_change(move |st: &mut State, v: f32, _| {
                    set_value(st, id, post, &key, number(v as f64))
                });
            }
            s.build(k)
        }
        Field::Number { .. } => boxed(&form.edits.get(key).cloned().unwrap_or_default(), ""),
        Field::Date { time: false, .. } => {
            let d = form
                .dates
                .get(key)
                .cloned()
                .unwrap_or_else(DateFieldState::empty);
            // The calendar opens over the window, drawn by `layer`; the card draws the field.
            date_field(&d, label, on, id, post, key).build(k, &mut Vec::new())
        }
        Field::Date { .. } => {
            let d = form
                .moments
                .get(key)
                .cloned()
                .unwrap_or_else(DateTimeFieldState::empty);
            moment_field(&d, label, on, id, post, key).build_with_picker(k, &mut Vec::new())
        }
        Field::Check { .. } => {
            let key = key.to_owned();
            let mut c = Checkbox::new(form.value(&key) == Value::Bool(true)).disabled(!on);
            if on {
                c = c.on_toggle(move |st: &mut State| {
                    let now = value_of(st, id, post, &key) == Value::Bool(true);
                    set_value(st, id, post, &key, Value::Bool(!now));
                });
            }
            super::check(c, label.to_owned(), k)
        }
        Field::Pick {
            options,
            many: false,
            ..
        } => {
            let now = form.value(key);
            let mut g = RadioGroup::new().label(label).disabled(!on);
            for o in options {
                let (key, v) = (key.to_owned(), o.value.clone());
                g = g.item(
                    RadioItem::new(o.label.clone(), now == o.value)
                        .on_select(move |st: &mut State| set_value(st, id, post, &key, v.clone())),
                );
            }
            g.build(k)
        }
        Field::Pick { options, .. } => {
            let now = form.value(key);
            let mut list = col().w_full().min_w(0.0).gap(6.0).child(small(label, k));
            for o in options {
                let ticked = now.as_array().is_some_and(|a| a.contains(&o.value));
                let (key, v) = (key.to_owned(), o.value.clone());
                let mut c = Checkbox::new(ticked).disabled(!on);
                if on {
                    c = c.on_toggle(move |st: &mut State| {
                        let mut list = value_of(st, id, post, &key)
                            .as_array()
                            .cloned()
                            .unwrap_or_default();
                        match list.iter().position(|x| *x == v) {
                            Some(i) => drop(list.remove(i)),
                            None => list.push(v.clone()),
                        }
                        set_value(st, id, post, &key, Value::Array(list));
                    });
                }
                list = list.child(super::check(c, o.label.clone(), k));
            }
            list
        }
    };
    // These four controls take the label as their accessible name only and draw nothing of it.
    let unlabelled = match f {
        Field::Text { .. } | Field::Date { .. } => true,
        Field::Number { min, max, .. } => min.is_none() || max.is_none(),
        _ => false,
    };
    let control = if unlabelled {
        col()
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .child(small(label, k))
            .child(control)
    } else {
        control
    };
    el().key(fkey).w_full().min_w(0.0).child(control)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};
    use serde_json::{Value, json};

    use super::super::thread::{Read, open};
    use super::*;
    use crate::fixtures::Fake;
    use crate::fixtures::thread::THREADS;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, colours, compare, has, home_settled, kept, press, read, rect, runtime,
        texts, until,
    };

    /// Tall enough that a thread's last posts and the reply box are all in sight.
    const TALL: (f32, f32) = (390.0, 2400.0);

    /// Thread `id` from the console's fixture, changed by `change`, served in its place.
    fn serve(fake: &Fake, id: u64, change: impl FnOnce(&mut Value)) {
        let body = THREADS.iter().find(|(t, _)| *t == id).unwrap().1;
        let mut thread: Value = serde_json::from_str(body).unwrap();
        change(&mut thread);
        fake.serve(&format!("/api/topics/{id}"), thread.to_string());
    }

    fn post(thread: &mut Value, id: u64) -> &mut Value {
        thread["posts"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|p| p["id"] == id)
            .unwrap()
    }

    fn shown(st: &State) -> Option<&Thread> {
        match st.top() {
            Screen::Thread(t) => Some(t),
            _ => None,
        }
    }

    /// The answers kept for topic 10 after a lost reply.
    fn kept_answers(st: &State) -> Option<Vec<(u64, Submitted)>> {
        crate::prefs::get(&st.prefs, &crate::ui::thread::unsure_answers_key(KEPT, 10))
    }

    /// Nothing is out for the thread: its read, a card's answer, nor its Send. An option picked
    /// on a question goes out through the thread's Send (`t.sending`), not `cards.sending`.
    fn settled(st: &State) -> bool {
        shown(st).is_some_and(|t| {
            !matches!(t.read, Read::Loading) && t.idle() && !t.cards.sending && !t.sending
        })
    }

    fn opened(fake: &Arc<Fake>, size: (f32, f32), id: u64) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(move |st, _| open(st, KEPT.into(), id, "Opened".into()));
        until(&mut rt, settled);
        rt
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        assert!(has(rt, key), "no {key}");
        crate::ui_tests::click(rt, key);
        until(rt, settled);
    }

    /// Frames until the card's height stops moving: a growing note animates it.
    fn still(rt: &mut Runtime<State>) {
        for _ in 0..120 {
            if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
                break;
            }
        }
    }

    fn typed(rt: &mut Runtime<State>, key: &str, words: &str) {
        click(rt, key);
        for c in words.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    /// The bodies sent to the address ending `tail`.
    fn sent(fake: &Fake, tail: &str) -> Vec<Value> {
        fake.written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with(tail))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect()
    }

    fn shows(rt: &Runtime<State>, words: &str) -> bool {
        texts(rt).iter().any(|t| t.contains(words))
    }

    #[test]
    fn a_picked_option_is_sent_by_the_cards_own_send_answer_not_the_composers_send() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        assert!(
            has(&rt, "send-answer-18"),
            "the card draws its own Send answer"
        );
        click(&mut rt, "send");
        assert!(sent(&fake, "/api/questions/18/answer").is_empty());
    }

    /// With an option picked, the box's Send sends the draft as a plain reply and never the
    /// answer; the card's own Send answer sends the option with the card's note, and leaves
    /// the box's draft where it is.
    fn only_the_cards_send_answer_answers(size: (f32, f32)) {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        assert!(!has(&rt, "send-answer-18"), "no Send answer before a pick");
        click(&mut rt, "pick-18-B");
        assert!(
            has(&rt, "send-answer-18"),
            "the card draws its own Send answer"
        );
        let card = rect(&rt, "question-18");
        let go = rect(&rt, "send-answer-18");
        assert!(
            go[1] + go[3] <= card[1] + card[3],
            "in the card: {card:?} {go:?}"
        );
        let send = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("send"));
        assert!(
            send.is_none_or(|e| e.disabled),
            "the box offers no Send for a pick alone"
        );
        typed(&mut rt, "reply", "Thinking");
        click(&mut rt, "send");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !t.sending && t.draft.text.is_empty())
        });
        assert!(sent(&fake, "/api/questions/18/answer").is_empty());
        assert_eq!(
            sent(&fake, "/api/topics/10/reply").len(),
            1,
            "a plain reply"
        );
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
            Some((18, "B".into())),
            "the pick stays for its card's Send answer"
        );
        typed(&mut rt, "reply", "Still thinking");
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Only for approvals");
        click(&mut rt, "send-answer-18");
        assert_eq!(
            sent(&fake, "/api/questions/18/answer"),
            [json!({"option": "B", "text": "Only for approvals"})]
        );
        assert_eq!(sent(&fake, "/api/topics/10/reply").len(), 1);
        let draft = read(&mut rt, |st| shown(st).unwrap().draft.text.clone());
        assert_eq!(draft, "Still thinking", "the box's draft is not the note");
    }

    #[test]
    fn on_iphone_only_the_cards_send_answer_answers_and_the_boxs_send_replies() {
        only_the_cards_send_answer_answers(PHONE);
    }

    #[test]
    fn on_the_mac_only_the_cards_send_answer_answers_and_the_boxs_send_replies() {
        only_the_cards_send_answer_answers((MAC.0, 2400.0));
    }

    #[test]
    fn a_question_to_the_owner_answers_with_the_option_picked_and_the_cards_note() {
        let fake = Arc::new(Fake::console());
        let rt = opened(&fake, PHONE, 10);
        assert!(has(&rt, "question-18") && has(&rt, "pick-18-A") && has(&rt, "option-18-B"));
        assert!(shows(&rt, "Asks you") && shows(&rt, "Design recommends this."));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
            Some((18, "B".into()))
        );
        // Add a note and Send answer sit at the card's foot, under the choices, inside it. Add
        // a note opens the card's own note under the choices, focused, and goes; what it holds
        // goes with the answer as its note.
        let (picks, note) = (rect(&rt, "pick-18-B"), rect(&rt, "add-note-18"));
        assert!(note[1] >= picks[1] + picks[3], "{picks:?} {note:?}");
        let (card, go) = (rect(&rt, "question-18"), rect(&rt, "send-answer-18"));
        assert!(go[1] >= picks[1] + picks[3], "{picks:?} {go:?}");
        assert!(
            go[1] + go[3] <= card[1] + card[3],
            "in the card: {card:?} {go:?}"
        );
        click(&mut rt, "add-note-18");
        assert!(!has(&rt, "add-note-18"), "once open, Add a note is gone");
        let (picks, card, field) = (
            rect(&rt, "pick-18-B"),
            rect(&rt, "question-18"),
            rect(&rt, "note-18"),
        );
        assert!(field[1] >= picks[1] + picks[3], "{picks:?} {field:?}");
        assert!(
            field[1] + field[3] <= card[1] + card[3],
            "in the card: {card:?} {field:?}"
        );
        compare(&mut rt, "card-question-picked");
        typed(&mut rt, "note-18", "Only for approvals");
        click(&mut rt, "send-answer-18");
        assert_eq!(
            sent(&fake, "/api/questions/18/answer"),
            [json!({"option": "B", "text": "Only for approvals"})]
        );
        // Taken: the pick is gone, and no plain reply went with it.
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
            None
        );
        assert!(sent(&fake, "/api/topics/10/reply").is_empty());
    }

    #[test]
    fn a_cleared_note_stays_open_and_sends_no_note() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "x");
        rt.update(|st, _| {
            if let Some(c) = cards(st, 10) {
                c.notes.insert(18, TextEdit::default());
            }
        });
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "note-18") && !has(&rt, "add-note-18"));
        click(&mut rt, "send-answer-18");
        assert_eq!(
            sent(&fake, "/api/questions/18/answer"),
            [json!({"option": "B"})]
        );
    }

    #[test]
    fn a_note_not_sent_is_kept_after_leaving_the_thread_and_goes_once_the_card_is_answered() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Only for approvals");
        assert!(read(&mut rt, |st| {
            crate::prefs::get::<Vec<(u64, String)>>(&st.prefs, &notes_kept())
                == Some(vec![(18, "Only for approvals".into())])
        }));
        rt.update(|st, _| crate::ui::back(st));
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !t.reading && t.idle())
        });
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().cards.note(18)),
            "Only for approvals"
        );
        assert!(has(&rt, "note-18") && !has(&rt, "add-note-18"));
        // Another client answers it: the next read clears the note and its kept copy.
        fake.serve("/api/topics/10", edited(10, answered_elsewhere));
        rt.update(|st, _| refresh(st, 10));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !t.reading && t.cards.notes.is_empty())
        });
        assert!(read(&mut rt, |st| !st.prefs.contains(&notes_kept())));
    }

    fn notes_kept() -> String {
        format!("card-notes:thread:{KEPT}:10")
    }

    #[test]
    fn a_long_note_grows_to_five_lines_then_scrolls() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "one");
        let one = rect(&rt, "note-18")[3];
        for n in 2..=5 {
            press(&mut rt, Key::Enter);
            for c in format!("l{n}").chars() {
                press(&mut rt, Key::Text(c.to_string()));
            }
        }
        still(&mut rt);
        let five = rect(&rt, "note-18")[3];
        assert!(five > one, "grows with its lines: {one} {five}");
        for n in 6..=9 {
            press(&mut rt, Key::Enter);
            for c in format!("l{n}").chars() {
                press(&mut rt, Key::Text(c.to_string()));
            }
        }
        still(&mut rt);
        assert_eq!(
            read(&mut rt, |st| shown(st)
                .unwrap()
                .cards
                .note(18)
                .lines()
                .count()),
            9,
            "every line is kept, none clipped"
        );
        assert_eq!(
            rect(&rt, "note-18")[3],
            five,
            "past five lines it scrolls, not grows"
        );
        // The field's own viewport holds the last line, with the caret in it, and the text
        // above is scrolled out of sight, not cut off.
        let inside = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| {
                    !e.exiting
                        && e.key.as_deref() == Some(key)
                        && e.path.contains("question-18")
                        && e.path.contains("note-18")
                })
                .unwrap_or_else(|| panic!("no {key} in the note"))
        };
        let (view, input) = (inside("scroll"), inside("input"));
        let caret = input.caret.expect("the note's caret");
        assert!(
            caret[1] >= view.rect[1] - 0.5
                && caret[1] + caret[3] <= view.rect[1] + view.rect[3] + 0.5,
            "the caret is in view: {caret:?} in {:?}",
            view.rect
        );
        assert!(
            input.rect[3] > view.rect[3] + 20.0 && input.rect[1] < view.rect[1] - 20.0,
            "the text is longer than its viewport and scrolled to the end: {:?} in {:?}",
            input.rect,
            view.rect
        );
    }

    #[test]
    fn add_a_note_opens_a_focused_field_on_the_card() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        click(&mut rt, "add-note-18");
        let focused = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .map(|e| e.path);
        assert!(
            focused
                .as_ref()
                .is_some_and(|p| p.contains("/note-18/") && p.ends_with("/input")),
            "focus is not on the note field: {focused:?}"
        );
    }

    #[test]
    fn a_card_shown_beside_home_opens_a_focused_note_field_and_sends_the_note() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, (1200.0, 1400.0), 10);
        assert!(
            has(&rt, "rail") && has(&rt, "home"),
            "the card is not on Home"
        );
        click(&mut rt, "pick-18-B");
        click(&mut rt, "add-note-18");
        assert!(has(&rt, "note-18") && !has(&rt, "add-note-18"));
        let focused = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .map(|e| e.path);
        assert!(
            focused
                .as_ref()
                .is_some_and(|p| p.contains("/note-18/") && p.ends_with("/input")),
            "focus is not on the note field: {focused:?}"
        );
        typed(&mut rt, "note-18", "Only for approvals");
        click(&mut rt, "send-answer-18");
        let bodies = sent(&fake, "/api/questions/18/answer");
        assert_eq!(bodies.len(), 1);
        assert!(
            bodies[0].to_string().contains("Only for approvals"),
            "{:?}",
            bodies[0]
        );
    }

    #[test]
    fn a_note_not_sent_is_there_when_the_app_opens_again_on_the_same_file() {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-app-note-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(file.clone());
        prefs.set("origin", KEPT).unwrap();
        let mut first = runtime(&fake, prefs, TALL);
        first.update(|st, _| home::refresh(st));
        until(&mut first, home_settled);
        first.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut first, settled);
        click(&mut first, "add-note-18");
        typed(&mut first, "note-18", "Only for approvals");
        drop(first);
        // Another run, on the file the first one wrote.
        let mut second = runtime(&fake, rune::prefs::Prefs::at(file), TALL);
        second.update(|st, _| home::refresh(st));
        until(&mut second, home_settled);
        second.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut second, settled);
        assert!(has(&second, "note-18") && !has(&second, "add-note-18"));
        assert_eq!(
            read(&mut second, |st| shown(st).unwrap().cards.note(18)),
            "Only for approvals"
        );
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_refused_answer_says_why_under_the_card() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(409, r#"{"error":"the question was answered"}"#);
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-A");
        click(&mut rt, "send-answer-18");
        assert!(has(&rt, "card-error-18"));
    }

    #[test]
    fn an_answered_question_folds_to_one_row_and_show_unfolds_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 30);
        assert!(has(&rt, "question-34") && has(&rt, "chip-34") && has(&rt, "unfold-34"));
        assert!(shows(&rt, "A. Move now with 2 workers"));
        // The answer's own post is not drawn; its note shows under the row.
        assert!(!shows(&rt, "A, move now."));
        assert!(shows(&rt, "2 workers keep up with a normal day"));
        assert!(!has(&rt, "option-34-A"));
        compare(&mut rt, "card-question-folded");
        click(&mut rt, "unfold-34");
        assert!(has(&rt, "option-34-A") && has(&rt, "answered-34"));
        assert!(shows(
            &rt,
            "Switchyard's answer: A, Move now with 2 workers"
        ));
        assert!(!has(&rt, "pick-34-A"));
        click(&mut rt, "unfold-34");
        assert!(!has(&rt, "option-34-A"));
    }

    #[test]
    fn an_owner_option_answer_folded_into_its_card_shows_its_receipt_tick() {
        /// The labels of the elements whose key starts with `key` (other owner posts carry ticks).
        fn labels(rt: &Runtime<State>, key: &str) -> Vec<String> {
            crate::ui_tests::on_screen(rt)
                .into_iter()
                .filter(|e| e.key.as_deref().unwrap_or("").starts_with(key))
                .filter_map(|e| e.label)
                .collect()
        }
        /// The colours rendered on the tick: `bg=… ink=…`, as the kept drawings write them.
        fn tick_colours(rt: &mut Runtime<State>) -> String {
            let screen = rect(rt, "kit-root");
            let at = rect(rt, "tick-35");
            let (w, h, rgba) = rt
                .capture_subtree_pixels("kit-root")
                .expect("the screen renders with no window")
                .to_rgba()
                .expect("the render has pixels");
            colours(w, h, &rgba, w as f32 / screen[2], at)
        }
        // Stored, not yet picked up: grey, "Sent", and no plain Answered check beside it.
        let fake = Arc::new(Fake::console());
        serve(&fake, 30, |t| {
            let p = post(t, 35);
            p["sender"] = json!("owner");
            p["picked_up"] = json!([]);
            p["picked_up_by_all"] = json!(false);
        });
        let mut rt = opened(&fake, TALL, 30);
        assert!(has(&rt, "chip-34"), "the question is folded");
        assert!(
            has(&rt, "tick-35"),
            "the folded row carries the answer's receipt tick"
        );
        assert_eq!(labels(&rt, "tick-35"), ["Sent"]);
        assert!(
            !labels(&rt, "").contains(&"Answered".to_owned()),
            "the tick replaces the check"
        );
        let grey = tick_colours(&mut rt);

        // Picked up by every role: the tick says by whom and when.
        let fake = Arc::new(Fake::console());
        serve(&fake, 30, |t| {
            let p = post(t, 35);
            p["sender"] = json!("owner");
            p["picked_up"] = json!([{"role": "surveyor", "at": 1_796_209_810_000u64}]);
            p["picked_up_by_all"] = json!(true);
        });
        let mut rt = opened(&fake, TALL, 30);
        let own = labels(&rt, "tick-35").concat();
        // "Picked up by Surveyor, HH:MM": the role and the time, in the device's zone.
        let time_ok = |x: &String| {
            x.strip_prefix("Picked up by Surveyor, ").is_some_and(|t| {
                let b = t.as_bytes();
                b.len() == 5 && b[2] == b':' && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit())
            })
        };
        assert!(time_ok(&own), "{own:?}");
        // Filled blue once every role has picked it up: not the grey of the stored tick.
        let blue = tick_colours(&mut rt);
        assert_ne!(blue, grey, "blue is not grey");
        assert!(!labels(&rt, "").contains(&"Answered".to_owned()));
    }

    #[test]
    fn a_question_never_answered_in_a_closed_thread_is_read_only_and_says_not_answered() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            t["state"] = json!("closed");
            t["owes"] = json!([]);
        });
        let rt = opened(&fake, TALL, 10);
        assert!(has(&rt, "question-18") && has(&rt, "not-answered-18"));
        assert!(!has(&rt, "pick-18-A"));
    }

    #[test]
    fn a_withdrawn_question_shows_its_resolution_with_no_answer_controls() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            t["state"] = json!("closed");
            t["owes"] = json!([]);
            t["resolution"] = json!("Withdrawn: t-9 closed: buttons removed");
        });
        let rt = opened(&fake, TALL, 10);
        assert!(
            has(&rt, "question-18") && has(&rt, "withdrawn-18"),
            "the card says so"
        );
        assert!(!has(&rt, "not-answered-18") && !has(&rt, "pick-18-A"));
        assert!(shows(&rt, "Withdrawn: t-9 closed: buttons removed"));
        assert!(!shows(&rt, "Asks you"));
    }

    #[test]
    fn a_withdrawn_form_card_shows_its_resolution_and_neither_fields_nor_buttons() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            with_card(every_field())(t);
            t["state"] = json!("closed");
            t["owes"] = json!([]);
            t["resolution"] = json!("Withdrawn: t-9 closed: buttons removed");
        });
        let rt = opened(&fake, TALL, 10);
        assert!(has(&rt, "question-18") && has(&rt, "withdrawn-18"));
        assert!(shows(&rt, "Withdrawn: t-9 closed: buttons removed"));
        assert!(
            !has(&rt, "form-18")
                && !has(&rt, "button-18-go")
                && !has(&rt, "button-18-skip")
                && !has(&rt, "field-18-why"),
            "no form and no buttons under the resolution line"
        );
    }

    /// One field of each kind, as console-cards.md version 1 draws them.
    fn every_field() -> Value {
        json!({
            "v": 1,
            "fields": [
                {"type": "note", "text": "Pick a window for the restart."},
                {"key": "why", "type": "text", "label": "Anything to keep running", "lines": "many"},
                {"key": "hours", "type": "number", "label": "Hours", "min": 1, "max": 8, "step": 1},
                {"key": "lanes", "type": "number", "label": "Lanes to hold"},
                {"key": "day", "type": "date", "label": "Day"},
                {"key": "warn", "type": "check", "label": "Warn the roles first"},
                {"key": "host", "type": "pick", "label": "Machine",
                 "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]},
                {"key": "hosts", "type": "pick", "label": "Machines to restart", "many": true,
                 "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]}
            ],
            "buttons": [
                {"id": "go", "label": "Schedule it", "says": "Schedule the window", "primary": true},
                {"id": "skip", "label": "Not this week", "says": "No window this week"}
            ],
            "values": {"why": "", "hours": 2, "lanes": 3, "day": "2026-12-10", "warn": false,
                       "host": "box", "hosts": ["box", "mac"]}
        })
    }

    fn with_card(card: Value) -> impl FnOnce(&mut Value) {
        move |t| {
            let p = post(t, 18);
            p["question"]["options"] = json!([]);
            p["card"] = card;
            p["card_text"] = json!(
                "Pick a window for the restart.\nDay: 2026-12-10\n[Schedule it] [Not this week]"
            );
        }
    }

    #[test]
    fn a_form_card_draws_each_field_kind_and_sends_its_values_with_the_button() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(every_field()));
        let mut rt = opened(&fake, TALL, 10);
        for key in ["why", "hours", "lanes", "day", "warn", "host", "hosts"] {
            assert!(has(&rt, &format!("field-18-{key}")), "no field {key}");
        }
        assert!(shows(&rt, "Pick a window for the restart."));
        // A card's question takes no option buttons: the card's buttons answer it.
        assert!(!has(&rt, "pick-18-A") && has(&rt, "button-18-go") && has(&rt, "button-18-skip"));
        compare(&mut rt, "card-form");
        typed(&mut rt, "field-18-why", "the review lane");
        rt.update(|st, _| {
            set_value(st, 10, 18, "warn", Value::Bool(true));
            set_value(st, 10, 18, "host", json!("mac"));
            set_value(st, 10, 18, "hosts", json!(["box"]));
        });
        click(&mut rt, "button-18-go");
        assert_eq!(
            sent(&fake, "/api/questions/18/answer"),
            [
                json!({"source": "go", "values": {"why": "the review lane", "hours": 2, "lanes": 3,
                "day": "2026-12-10", "warn": true, "host": "mac", "hosts": ["box"]}})
            ]
        );
    }

    #[test]
    fn every_form_field_shows_its_label_as_text() {
        let mut card = every_field();
        card["fields"].as_array_mut().unwrap().extend([
            json!({"key": "at", "type": "date", "time": true, "label": "Restart at"}),
            json!({"key": "who", "type": "text", "label": "Who to tell"}),
        ]);
        card["values"]["at"] = json!("2026-12-10T09:00");
        card["values"]["who"] = json!("");
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(card.clone()));
        let rt = opened(&fake, TALL, 10);
        let shown = texts(&rt);
        let missing: Vec<&str> = card["fields"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["label"].as_str())
            .filter(|label| !shown.iter().any(|t| t == label))
            .collect();
        assert!(missing.is_empty(), "labels not shown as text: {missing:?}");
    }

    #[test]
    fn a_date_field_is_rune_s_picker_and_sends_the_day_picked_on_its_calendar() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(every_field()));
        let mut rt = opened(&fake, TALL, 10);
        assert!(has(&rt, "date-18-day") && !has(&rt, "date-18-day-calendar"));
        click(&mut rt, "date-18-day-picker");
        // The calendar opens over the window, at the card's day.
        assert!(has(&rt, "date-18-day-calendar"));
        click(&mut rt, "date-18-day-calendar-day-2026-12-17");
        assert!(!has(&rt, "date-18-day-calendar"));
        click(&mut rt, "button-18-go");
        assert_eq!(sent(&fake, "/answer")[0]["values"]["day"], "2026-12-17");
    }

    /// A form whose day field has a time, starting at `at`.
    fn with_time(at: &str) -> Value {
        let mut card = every_field();
        card["fields"][4] = json!({"key": "day", "type": "date", "label": "Day", "time": true,
            "min": "2026-12-01", "max": "2026-12-31T12:00"});
        card["values"]["day"] = json!(at);
        card
    }

    #[test]
    fn a_date_field_with_a_time_is_rune_s_date_and_time_picker_and_keeps_the_time_on_a_new_day() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(with_time("2026-12-10T09:30")));
        let mut rt = opened(&fake, TALL, 10);
        assert!(has(&rt, "date-18-day") && !has(&rt, "date-18-day-calendar"));
        click(&mut rt, "date-18-day-picker");
        assert!(has(&rt, "date-18-day-calendar"));
        click(&mut rt, "date-18-day-calendar-day-2026-12-17");
        assert!(!has(&rt, "date-18-day-calendar"));
        click(&mut rt, "button-18-go");
        assert_eq!(
            sent(&fake, "/answer")[0]["values"]["day"],
            "2026-12-17T09:30"
        );
    }

    #[test]
    fn a_day_and_time_outside_min_and_max_or_not_picked_is_not_sent() {
        for (at, ok) in [
            ("2026-12-31T12:00", true),
            ("2026-12-31T12:01", false),
            ("2026-11-30T23:59", false),
            ("10 Dec", false),
        ] {
            let fake = Arc::new(Fake::console());
            serve(&fake, 10, with_card(with_time(at)));
            let mut rt = opened(&fake, TALL, 10);
            click(&mut rt, "button-18-go");
            assert_eq!(sent(&fake, "/answer").len(), usize::from(ok), "{at}");
            if !ok {
                assert!(shows(&rt, "Day: write "), "{at}: {:?}", texts(&rt));
            }
        }
    }

    /// Presses the words `words` drawn inside the field `field`, in the middle of the text.
    fn press_words(rt: &mut Runtime<State>, field: &str, words: &str) {
        let at = crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.path.contains(field) && e.text.as_deref() == Some(words))
            .unwrap_or_else(|| panic!("no {words:?} in {field}"))
            .rect;
        let (x, y) = (at[0] + at[2] / 2.0, at[1] + at[3] / 2.0);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        until(rt, settled);
    }

    #[test]
    fn pressing_the_words_of_a_check_or_a_pick_option_toggles_it() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(every_field()));
        let mut rt = opened(&fake, TALL, 10);
        let value = |rt: &mut Runtime<State>, key: &str| {
            let mut v = Value::Null;
            rt.update(|st, _| v = value_of(st, 10, 18, key));
            v
        };
        press_words(&mut rt, "field-18-warn", "Warn the roles first");
        assert_eq!(value(&mut rt, "warn"), json!(true));
        press_words(&mut rt, "field-18-hosts", "The Mac");
        assert_eq!(value(&mut rt, "hosts"), json!(["box"]));
    }

    #[test]
    fn a_form_card_with_a_wrong_number_or_date_says_which_and_sends_nothing() {
        let fake = Arc::new(Fake::console());
        let mut card = every_field();
        card["values"]["lanes"] = json!(null);
        card["values"]["day"] = json!("10 Dec");
        serve(&fake, 10, with_card(card));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "button-18-go");
        assert!(has(&rt, "card-error-18") && shows(&rt, "Lanes to hold: write a number"));
        typed(&mut rt, "field-18-lanes", "4");
        click(&mut rt, "button-18-go");
        assert!(shows(&rt, "Day: write it as YYYY-MM-DD"));
        assert!(sent(&fake, "/answer").is_empty());
    }

    #[test]
    fn a_form_card_over_24_kb_is_refused_before_it_is_sent() {
        let fake = Arc::new(Fake::console());
        let mut card = every_field();
        card["values"]["why"] = json!("x".repeat(25 * 1024));
        serve(&fake, 10, with_card(card));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "button-18-go");
        assert!(has(&rt, "card-error-18") && shows(&rt, "too long"));
        assert!(sent(&fake, "/answer").is_empty());
    }

    #[test]
    fn an_answered_form_card_is_read_only_with_the_values_sent_and_the_button_named() {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, |t| {
            with_card(every_field())(t);
            post(t, 18)["answered"] = json!(19);
            t["owes"] = json!([]);
            let mut answer = post(t, 17).clone();
            answer["id"] = json!(19);
            answer["sender"] = json!("owner");
            answer["kind"] = json!("answer");
            answer["reply_to"] = json!(18);
            answer["text"] = json!("Schedule the window");
            answer["card_answer"] = json!({"source": "go", "values": {"why": "the review lane", "hours": 5,
                "lanes": 3, "day": "2026-12-11", "warn": true, "host": "mac", "hosts": []},
                "changed": ["why"], "signed": false});
            t["posts"].as_array_mut().unwrap().push(answer);
        });
        let mut rt = opened(&fake, TALL, 10);
        assert!(has(&rt, "pressed-18") && shows(&rt, "You pressed Schedule it."));
        compare(&mut rt, "card-form-answered");
        click(&mut rt, "button-18-skip");
        assert!(sent(&fake, "/answer").is_empty());
    }

    #[test]
    fn a_card_of_a_later_version_or_an_unknown_field_shows_its_text_form() {
        for card in [
            json!({"v": 2, "fields": [], "buttons": [], "values": {}}),
            json!({"v": 1, "fields": [{"key": "c", "type": "colour", "label": "Colour"}],
                   "buttons": [{"id": "go", "label": "Go", "says": "Go"}], "values": {}}),
        ] {
            let fake = Arc::new(Fake::console());
            serve(&fake, 10, with_card(card));
            let rt = opened(&fake, TALL, 10);
            assert!(has(&rt, "card-text-18") && has(&rt, "card-newer-18"));
            assert!(shows(&rt, "[Schedule it] [Not this week]"));
            assert!(shows(
                &rt,
                "This card needs a newer Yard to draw it. Answer it in a reply."
            ));
            assert!(!has(&rt, "button-18-go"));
        }
    }

    /// The thread `id` of the fixtures, changed by `change`, as the console would serve it.
    fn edited(id: u64, change: impl FnOnce(&mut Value)) -> String {
        let body = THREADS.iter().find(|(t, _)| *t == id).unwrap().1;
        let mut thread: Value = serde_json::from_str(body).unwrap();
        change(&mut thread);
        thread.to_string()
    }

    /// Question 18 of thread 10, answered by `owner` with `text` in a post of its own.
    fn answered_elsewhere(t: &mut Value) {
        let mut answer = post(t, 17).clone();
        answer["id"] = json!(900);
        answer["sender"] = json!("owner");
        answer["kind"] = json!("answer");
        answer["text"] = json!("B. Only on the box");
        post(t, 18)["answered"] = json!(900);
        t["posts"].as_array_mut().unwrap().push(answer);
        t["owes"] = json!([]);
    }

    const ANSWER: &str = "POST /api/questions/18/answer";
    #[test]
    fn an_answer_in_the_window_whose_question_is_above_it_is_still_drawn() {
        let fake = Arc::new(Fake::console());
        // 99 posts between question 34 and its answer 35, so the window of 100 starts after 34.
        fake.serve(
            "/api/topics/30",
            edited(30, |t| {
                let posts = t["posts"].as_array_mut().unwrap();
                let at = posts.iter().position(|p| p["id"] == 35).unwrap();
                let filler = posts[0].clone();
                for n in 0..99 {
                    let mut p = filler.clone();
                    p["id"] = json!(5000 + n);
                    p["kind"] = json!("reply");
                    p["question"] = json!(null);
                    p["answered"] = json!(null);
                    p["text"] = json!(format!("filler {n}"));
                    posts.insert(at + n as usize, p);
                }
            }),
        );
        let rt = opened(&fake, TALL, 30);
        assert!(!has(&rt, "question-34"), "the question is above the window");
        assert!(
            shows(&rt, "2 workers keep up with a normal day"),
            "its answer is a post of the window: {:?}",
            texts(&rt)
        );
    }

    #[test]
    fn a_pick_and_its_error_go_when_another_client_answers_the_question() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-A");
        assert!(has(&rt, "send-answer-18"));
        fake.serve("/api/topics/10", edited(10, answered_elsewhere));
        rt.update(|st, _| refresh(st, 10));
        until(&mut rt, settled);
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
            None
        );
        assert!(!has(&rt, "send-answer-18"), "no Send answer for it now");
        assert!(has(&rt, "chip-18"), "the question is its folded row");
    }

    #[test]
    fn an_answer_the_console_took_but_did_not_confirm_settles_to_answered_on_the_next_read() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_elsewhere));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        click(&mut rt, "send-answer-18");
        assert!(
            !has(&rt, "card-error-18"),
            "no 'Not sent' for an answer that was taken"
        );
        assert!(has(&rt, "chip-18"));
    }

    #[test]
    fn an_answer_that_never_arrived_says_so_once_the_read_shows_it_still_waits() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-A");
        click(&mut rt, "send-answer-18");
        assert!(has(&rt, "card-error-18"));
        assert!(
            shows(&rt, "Not sent: Yard did not answer"),
            "{:?}",
            texts(&rt)
        );
        assert!(!shows(&rt, "Checking"));
    }

    #[test]
    fn a_keep_list_answer_is_signed_for_its_body_before_it_is_taken() {
        let fake = Arc::new(Fake::console());
        fake.require_signing("/api/questions/18/answer");
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-A");
        click(&mut rt, "send-answer-18");
        let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(asked["path"], "/api/questions/18/answer");
        assert_eq!(asked["body"], r#"{"option":"A"}"#);
        assert!(fake.headers()[0].1.starts_with("X-Yard-Challenge: "));
        assert!(!has(&rt, "card-error-18"));
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().cards.pick.clone()),
            None
        );
    }

    /// A console that wants a session: sign-in gives `tok-1`, a write without it is 401
    /// `sign_in`, and the app's device passkey signs.
    fn needs_sign_in(fake: &Fake, rt: &mut Runtime<State>) -> Arc<crate::fixtures::Passkeys> {
        fake.answer_auth(
            "/auth/login/options",
            200,
            r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#,
        );
        fake.answer_auth(
            "/auth/login",
            200,
            r#"{"ok":true,"text":"Signed in","token":"tok-1","expires_at":1}"#,
        );
        fake.require_session("tok-1");
        let passkey = Arc::new(crate::fixtures::Passkeys::signing());
        let shared = Arc::clone(&passkey);
        rt.update(move |st, _| st.passkey = shared);
        passkey
    }

    fn signing_in(st: &State) -> bool {
        st.signin.open
    }

    #[test]
    fn a_form_answer_refused_for_want_of_a_session_opens_the_sheet_and_sends_the_same_values_once_more()
     {
        let fake = Arc::new(Fake::console());
        serve(&fake, 10, with_card(every_field()));
        let mut rt = opened(&fake, TALL, 10);
        needs_sign_in(&fake, &mut rt);
        typed(&mut rt, "field-18-why", "the review lane");
        crate::ui_tests::tap(&mut rt, "button-18-go");
        until(&mut rt, signing_in);
        assert!(
            !has(&rt, "card-error-18"),
            "the sheet answers it, not a line"
        );
        // What the owner changes while the sheet is up is not what is sent: the submission is.
        rt.update(|st, _| set_value(st, 10, 18, "warn", Value::Bool(true)));
        crate::ui_tests::tap(&mut rt, "signin-go");
        until(&mut rt, |st| !signing_in(st) && settled(st));
        let answers = sent(&fake, "/api/questions/18/answer");
        assert_eq!(
            answers.len(),
            2,
            "the refused write, then the one sent by itself"
        );
        assert_eq!(answers[0], answers[1]);
        assert_eq!(answers[1]["values"]["why"], "the review lane");
        assert_eq!(answers[1]["values"]["warn"], false);
        assert!(!has(&rt, "card-error-18"));
        let last = fake.heads().last().cloned().unwrap();
        assert!(last.contains(&("Authorization".into(), "Bearer tok-1".into())));
    }

    /// Thread 10 with question 18 answered, by the owner, in the words an option answer with a
    /// note is written as.
    fn answered_with_note(t: &mut Value) {
        answered_elsewhere(t);
        let answer = t["posts"].as_array_mut().unwrap().last_mut().unwrap();
        answer["text"] = json!("B. Only on the box\nOnly for approvals");
        answer["at"] = json!(i64::MAX / 2);
    }

    #[test]
    fn an_option_answer_taken_whose_reply_was_lost_clears_the_note_it_sent_from_the_card() {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_with_note));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Only for approvals");
        click(&mut rt, "send-answer-18");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
        });
        assert_eq!(sent(&fake, "/api/questions/18/answer").len(), 1);
        assert!(
            read(&mut rt, |st| shown(st).unwrap().cards.notes.is_empty()),
            "the note was sent with the answer: it is not a note to send again"
        );
        assert!(!has(&rt, "card-error-18"));
    }

    #[test]
    fn an_option_answer_not_taken_after_a_lost_reply_keeps_its_note_and_a_different_answer_does_not_clear_it()
     {
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Only for approvals");
        click(&mut rt, "send-answer-18");
        assert!(
            shows(&rt, "Not sent: Yard did not answer"),
            "{:?}",
            texts(&rt)
        );
        let note = read(&mut rt, |st| shown(st).unwrap().cards.note(18));
        assert_eq!(note, "Only for approvals");

        // Another client answered it, in other words: the owner's note was not sent.
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_elsewhere));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        typed(&mut rt, "reply", "Only for approvals");
        click(&mut rt, "send-answer-18");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
        });
        // The answer sent no draft, so the box keeps it whoever answered.
        let draft = read(&mut rt, |st| shown(st).unwrap().draft.text.clone());
        assert_eq!(draft, "Only for approvals");
    }

    #[test]
    fn an_option_answer_whose_reply_was_lost_is_still_known_after_leaving_the_thread() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        typed(&mut rt, "reply", "Only for approvals");
        // The answer got no reply, and the read that checks it cannot be made either.
        fake.fall_silent();
        rt.update(|st, _| {
            let sent = Submitted {
                draft: "Only for approvals".into(),
                note: "Only for approvals".into(),
                files: Vec::new(),
                at: 0,
            };
            unsure(st, 10, 18, sent);
        });
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
        rt.update(|st, _| crate::ui::back(st));
        // The console had taken it. Reopened, the thread settles it and clears the reply box.
        fake.come_back();
        fake.serve("/api/topics/10", edited(10, answered_with_note));
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
        });
        let draft = read(&mut rt, |st| shown(st).unwrap().draft.text.clone());
        assert_eq!(draft, "", "its note went with the answer");
        assert!(read(&mut rt, |st| { kept_answers(st).is_none() }));
    }

    #[test]
    fn an_option_answer_whose_reply_was_lost_after_leaving_the_thread_clears_its_note_on_reopening()
    {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "pick-18-B");
        click(&mut rt, "add-note-18");
        typed(&mut rt, "note-18", "Only for approvals");
        // The console stores the answer, but its reply is lost, and the owner leaves first.
        fake.lose_writes(true);
        fake.after_write(ANSWER, "/api/topics/10", edited(10, answered_with_note));
        fake.hold_writes();
        crate::ui_tests::tap(&mut rt, "send-answer-18");
        rt.frame(1.0 / 60.0);
        rt.update(|st, _| crate::ui::back(st));
        // The write runs on a worker: only once the console has stored this answer and served
        // its after-page may it fall silent. (The thread's own /seen write does not count.)
        assert!(
            fake.wait_for_handled(
                "/api/questions/18/answer",
                std::time::Duration::from_secs(30)
            ),
            "the answer reached the console"
        );
        fake.fall_silent();
        fake.release_writes();
        until(&mut rt, |st| {
            kept_answers(st).is_some_and(|k| {
                k.iter()
                    .any(|(p, s)| *p == 18 && s.note == "Only for approvals")
            })
        });
        fake.come_back();
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.cards.unsure.is_empty() && !t.reading)
        });
        assert!(
            read(&mut rt, |st| shown(st).unwrap().cards.notes.is_empty()),
            "its note went with the answer"
        );
    }

    /// Each of `typed` in a form with `field` as its lanes field, pressed with Schedule it.
    fn lanes_with(field: Value, typed_in: &str) -> (Arc<Fake>, Runtime<State>) {
        let fake = Arc::new(Fake::console());
        let mut card = every_field();
        card["fields"][3] = field;
        serve(&fake, 10, with_card(card));
        let mut rt = opened(&fake, TALL, 10);
        rt.update(|st, _| {
            if let Some(f) = cards(st, 10).and_then(|c| c.forms.get_mut(&18)) {
                f.edits.insert("lanes".into(), TextEdit::new(""));
            }
        });
        typed(&mut rt, "field-18-lanes", typed_in);
        click(&mut rt, "button-18-go");
        (fake, rt)
    }

    #[test]
    fn a_number_outside_the_one_bound_it_has_is_not_sent() {
        let min = json!({"key": "lanes", "type": "number", "label": "Lanes to hold", "min": 1});
        let (fake, rt) = lanes_with(min.clone(), "0");
        assert!(
            shows(&rt, "Lanes to hold: write a number of at least 1"),
            "{:?}",
            texts(&rt)
        );
        assert!(sent(&fake, "/answer").is_empty());
        let (fake, _) = lanes_with(min, "1");
        assert_eq!(sent(&fake, "/answer")[0]["values"]["lanes"], 1);
        let max = json!({"key": "lanes", "type": "number", "label": "Lanes to hold", "max": 5});
        let (fake, rt) = lanes_with(max.clone(), "6");
        assert!(
            shows(&rt, "Lanes to hold: write a number of at most 5"),
            "{:?}",
            texts(&rt)
        );
        assert!(sent(&fake, "/answer").is_empty());
        let (fake, _) = lanes_with(max, "5");
        assert_eq!(sent(&fake, "/answer")[0]["values"]["lanes"], 5);
    }

    #[test]
    fn a_date_that_is_not_on_the_calendar_or_outside_its_bounds_is_not_sent() {
        for (day, ok) in [
            ("2026-12-10", true),
            ("2026-99-99", false),
            ("2026-02-29", false),
            ("2028-02-29", true),
            ("2026-04-31", false),
            ("2026-00-10", false),
        ] {
            assert_eq!(is_date(day, false), ok, "{day}");
        }
        assert!(is_date("2026-12-10T23:59", true));
        assert!(!is_date("2026-12-10T24:00", true));
        assert!(!is_date("2026-12-10T12:60", true));
        let fake = Arc::new(Fake::console());
        let mut card = every_field();
        card["values"]["day"] = json!("2026-99-99");
        serve(&fake, 10, with_card(card));
        let mut rt = opened(&fake, TALL, 10);
        click(&mut rt, "button-18-go");
        assert!(
            shows(&rt, "Day: write it as YYYY-MM-DD"),
            "{:?}",
            texts(&rt)
        );
        assert!(sent(&fake, "/answer").is_empty());
        // Inside its bounds, a day is sent; outside, it is not.
        for (day, ok) in [
            ("2026-12-10", true),
            ("2026-11-30", false),
            ("2027-01-01", false),
        ] {
            let fake = Arc::new(Fake::console());
            let mut card = every_field();
            card["fields"][4]["min"] = json!("2026-12-01");
            card["fields"][4]["max"] = json!("2026-12-31");
            card["values"]["day"] = json!(day);
            serve(&fake, 10, with_card(card));
            let mut rt = opened(&fake, TALL, 10);
            click(&mut rt, "button-18-go");
            assert_eq!(sent(&fake, "/answer").len(), usize::from(ok), "{day}");
            if !ok {
                assert!(
                    shows(&rt, "Day: write a date of 2026-1"),
                    "{day}: {:?}",
                    texts(&rt)
                );
            }
        }
    }
}
