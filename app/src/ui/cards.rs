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
mod tests;
