//! A form card's values as its controls hold them, the line that says which field is wrong, and
//! the edits to them and to a question card's note. Edit it when what a form field holds, what it
//! sends or how a control finds its value changes; sending the answer is `cards.rs`, and how a
//! card looks is `draw.rs`.

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use rune_kit::{
    DateField, DateFieldState, DateTimeField, DateTimeFieldState, DateTimeValue, DateValue,
};
use serde_json::{Map, Value};

use super::{Cards, cards};
use crate::client::thread::{Field, FormCard};
use crate::ui::{Screen, State};

/// A form card's values as the controls hold them: text boxes in `edits`, a date with no time in
/// `dates` and one with a time in `moments` (Rune's date pickers), the rest in `values`.
pub(super) struct Form {
    pub(super) edits: HashMap<String, TextEdit>,
    pub(super) dates: HashMap<String, DateFieldState>,
    pub(super) moments: HashMap<String, DateTimeFieldState>,
    /// Each date's label, for its calendar drawn over the window.
    pub(super) labels: HashMap<String, String>,
    pub(super) values: Map<String, Value>,
}

impl Form {
    pub(super) fn start(card: &FormCard, values: &Map<String, Value>) -> Form {
        let mut form = Form {
            edits: HashMap::new(),
            dates: HashMap::new(),
            moments: HashMap::new(),
            labels: HashMap::new(),
            values: Map::new(),
        };
        for f in &card.fields {
            let Some((key, _)) = f.named() else { continue };
            let v = values
                .get(key)
                .or_else(|| card.values.get(key))
                .cloned()
                .unwrap_or(Value::Null);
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

    pub(super) fn value(&self, key: &str) -> Value {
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

    /// Whether a field's condition is met, including the visibility of its dependency.
    pub(super) fn visible(&self, card: &FormCard, field: &Field) -> bool {
        fn visit(form: &Form, card: &FormCard, field: &Field, seen: &mut HashSet<String>) -> bool {
            let Some(condition) = field.rules().and_then(|r| r.show_when.as_ref()) else {
                return true;
            };
            if !seen.insert(condition.field.clone()) {
                return false;
            }
            let Some(other) = card
                .fields
                .iter()
                .find(|f| f.named().is_some_and(|(key, _)| key == condition.field))
            else {
                return false;
            };
            if !visit(form, card, other, seen) {
                return false;
            }
            let value = form.value(&condition.field);
            match other {
                Field::Number { .. } => {
                    let number = value.as_f64().or_else(|| {
                        value
                            .as_str()?
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .filter(|n| n.is_finite())
                    });
                    number
                        .zip(condition.equals.as_f64())
                        .is_some_and(|(a, b)| a == b)
                }
                Field::Pick { many: true, .. } => {
                    match (value.as_array(), condition.equals.as_array()) {
                        (Some(a), Some(b)) => a.len() == b.len() && a.iter().all(|v| b.contains(v)),
                        _ => false,
                    }
                }
                _ => value == condition.equals,
            }
        }
        visit(self, card, field, &mut HashSet::new())
    }

    pub(super) fn rule_error(&self, field: &Field) -> Option<String> {
        let (key, label) = field.named()?;
        let rules = field.rules()?;
        let value = self.value(key);
        let empty = match &value {
            Value::Null | Value::Bool(false) => true,
            Value::String(s) => s.is_empty(),
            Value::Array(a) => a.is_empty(),
            _ => false,
        };
        if rules.required && empty {
            return Some(format!("{label}: required"));
        }
        if let Field::Text { .. } = field {
            let len = value.as_str().unwrap_or("").chars().count();
            if rules.min_len.is_some_and(|min| len < min) {
                return Some(format!(
                    "{label}: enter at least {} characters",
                    rules.min_len.unwrap()
                ));
            }
            if rules.max_len.is_some_and(|max| len > max) {
                return Some(format!(
                    "{label}: enter at most {} characters",
                    rules.max_len.unwrap()
                ));
            }
        }
        None
    }

    /// The values to send, or the line that says which field is wrong.
    pub(super) fn read(&self, card: &FormCard) -> Result<Map<String, Value>, String> {
        let mut out = Map::new();
        for f in &card.fields {
            let Some((key, label)) = f.named() else {
                continue;
            };
            if !self.visible(card, f) {
                continue;
            }
            if let Some(error) = self.rule_error(f) {
                return Err(error);
            }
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
pub(super) fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        Value::from(n as i64)
    } else {
        Value::from(n)
    }
}

/// Whether `s` is a real day as `YYYY-MM-DD`, or a real day and minute as `YYYY-MM-DDTHH:MM`
/// with `time`.
pub(super) fn is_date(s: &str, time: bool) -> bool {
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
pub(super) fn note_edits(
    id: u64,
    post: u64,
) -> impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static {
    move |st| note_edit(st, id, post)
}

/// [`edit`] for a text box, which wants a closure over any borrow of the state.
pub(super) fn edits(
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
pub(super) fn date_field(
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
pub(super) fn moment_field(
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

pub(super) fn set_value(st: &mut State, id: u64, post: u64, key: &str, v: Value) {
    if let Some(form) = cards(st, id).and_then(|c| c.forms.get_mut(&post)) {
        form.values.insert(key.to_owned(), v);
    }
}

pub(super) fn value_of(st: &mut State, id: u64, post: u64, key: &str) -> Value {
    cards(st, id)
        .and_then(|c| c.forms.get(&post))
        .map_or(Value::Null, |f| f.value(key))
}

pub(super) fn flip(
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
