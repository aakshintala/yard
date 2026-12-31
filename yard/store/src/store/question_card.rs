//! A card on a question to the owner (`docs/design/console-cards.md`, The
//! format): fields, buttons and starting values a role writes as data, and
//! the owner's answer to it as data. Every check is here, so `yard card
//! check`, `yard post --card` and the console's answer give one verdict.

use serde_json::{Map, Value, json};

/// The card format's version, stored as `v`.
pub const CARD_VERSION: u64 = 1;
/// The most a card file may hold, in bytes.
pub const CARD_MAX_BYTES: usize = 16 * 1024;
/// The most a `text` field's value may hold, in bytes.
pub const TEXT_MAX_BYTES: usize = 8 * 1024;
/// The most an answer's request body may hold as sent, in bytes: a
/// `keep_list` answer sends it again as a JSON string inside the challenge
/// request, where escaping can at most double it, under the 64 KiB limit.
pub const ANSWER_MAX_BYTES: usize = 24 * 1024;

/// A card, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestionCard {
    fields: Vec<Field>,
    buttons: Vec<Button>,
    values: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
struct Field {
    /// None on a `note` only.
    key: Option<String>,
    label: String,
    kind: Kind,
    required: bool,
    show_when: Option<(String, Value)>,
    min_len: Option<u64>,
    max_len: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Note(String),
    Text {
        many: bool,
    },
    Number {
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
    },
    Date {
        time: bool,
        min: Option<String>,
        max: Option<String>,
    },
    Check,
    Pick {
        options: Vec<(String, String)>,
        many: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct Button {
    id: String,
    label: String,
    says: String,
}

/// The owner's answer to a card, checked: what `posts.card_answer` holds
/// but `signed`, and the answer's text.
#[derive(Debug, Clone, PartialEq)]
pub struct CardAnswer {
    pub source: String,
    pub values: Map<String, Value>,
    /// The keys whose value differs from its starting value, in the card's
    /// order.
    pub changed: Vec<String>,
    /// The button's `says`, then a line per changed field.
    pub text: String,
}

impl CardAnswer {
    /// `posts.card_answer`.
    pub fn stored(&self, signed: bool) -> Value {
        json!({
            "source": self.source,
            "values": self.values,
            "changed": self.changed,
            "signed": signed,
        })
    }
}

/// An object's members, refusing any key not in `allowed`.
fn object<'a>(
    value: &'a Value,
    at: &str,
    allowed: &[&str],
) -> Result<&'a Map<String, Value>, String> {
    let map = value
        .as_object()
        .ok_or_else(|| format!("{at} must be a JSON object"))?;
    if let Some(unknown) = map.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!(
            "{at}: unknown key `{unknown}` (it takes {})",
            allowed.join(", ")
        ));
    }
    Ok(map)
}

fn text_of(map: &Map<String, Value>, at: &str, name: &str) -> Result<String, String> {
    match map.get(name) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
        Some(Value::String(_)) => Err(format!("{at}: `{name}` is empty")),
        Some(_) => Err(format!("{at}: `{name}` must be a string")),
        None => Err(format!("{at}: `{name}` is missing")),
    }
}

fn flag(map: &Map<String, Value>, at: &str, name: &str) -> Result<bool, String> {
    match map.get(name) {
        None => Ok(false),
        Some(Value::Bool(set)) => Ok(*set),
        Some(_) => Err(format!("{at}: `{name}` must be true or false")),
    }
}

fn bound(map: &Map<String, Value>, at: &str, name: &str) -> Result<Option<f64>, String> {
    match map.get(name) {
        None => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|number| number.is_finite())
            .map(Some)
            .ok_or_else(|| format!("{at}: `{name}` must be a number")),
    }
}

/// Whether `text` is a calendar date, `YYYY-MM-DD`, or with `time` a date
/// and a time, `YYYY-MM-DDTHH:MM`.
fn is_date(text: &str, time: bool) -> bool {
    let (date, clock) = match (time, text.split_once('T')) {
        (true, Some((date, clock))) => (date, Some(clock)),
        (false, None) => (text, None),
        _ => return false,
    };
    let digits = |part: &str, len: usize| {
        (part.len() == len && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let mut parts = date.split('-');
    let (Some(year), Some(month), Some(day), None) = (
        parts.next().and_then(|p| digits(p, 4)),
        parts.next().and_then(|p| digits(p, 2)),
        parts.next().and_then(|p| digits(p, 2)),
        parts.next(),
    ) else {
        return false;
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    if day == 0 || day > days {
        return false;
    }
    match clock {
        None => true,
        Some(clock) => match clock.split_once(':') {
            Some((hour, minute)) => {
                digits(hour, 2).is_some_and(|h| h < 24) && digits(minute, 2).is_some_and(|m| m < 60)
            }
            None => false,
        },
    }
}

fn is_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl Field {
    /// How a refusal names the field: by its key, or by its place.
    fn named(&self, index: usize) -> String {
        match &self.key {
            Some(key) => format!("field `{key}`"),
            None => format!("field {} (note)", index + 1),
        }
    }

    fn parse(value: &Value, index: usize) -> Result<Field, String> {
        let place = format!("field {}", index + 1);
        let kind = value
            .get("type")
            .ok_or_else(|| format!("{place}: `type` is missing"))?
            .as_str()
            .ok_or_else(|| format!("{place}: `type` must be a string"))?;
        if kind == "note" {
            let map = object(value, &format!("{place} (note)"), &["type", "text"])?;
            let text = text_of(map, &format!("{place} (note)"), "text")?;
            return Ok(Field {
                key: None,
                label: String::new(),
                kind: Kind::Note(text),
                required: false,
                show_when: None,
                min_len: None,
                max_len: None,
            });
        }
        let key = match value.get("key") {
            Some(Value::String(key)) if is_key(key) => key.clone(),
            Some(Value::String(key)) => {
                return Err(format!(
                    "{place}: key `{key}` must be lowercase letters, digits and _"
                ));
            }
            Some(_) => return Err(format!("{place}: `key` must be a string")),
            None => return Err(format!("{place}: `key` is missing")),
        };
        let at = format!("field `{key}`");
        let allowed: &[&str] = match kind {
            "text" => &["type", "key", "label", "lines"],
            "number" => &["type", "key", "label", "min", "max", "step"],
            "date" => &["type", "key", "label", "time", "min", "max"],
            "check" => &["type", "key", "label"],
            "pick" => &["type", "key", "label", "options", "many"],
            other => {
                return Err(format!(
                    "{at}: unknown type `{other}` (note, text, number, date, check or pick)"
                ));
            }
        };
        let mut allowed = allowed.to_vec();
        allowed.extend(["required", "show_when"]);
        if kind == "text" {
            allowed.extend(["min_len", "max_len"]);
        }
        let map = object(value, &at, &allowed)?;
        let required = flag(map, &at, "required")?;
        let show_when = match map.get("show_when") {
            None => None,
            Some(value) => {
                let condition = object(value, &at, &["field", "equals"])?;
                let field = text_of(condition, &at, "field")?;
                let equals = condition
                    .get("equals")
                    .ok_or_else(|| format!("{at}: `show_when` needs `equals`"))?
                    .clone();
                Some((field, equals))
            }
        };
        let length = |name: &str| -> Result<Option<u64>, String> {
            map.get(name)
                .map(|v| {
                    v.as_u64()
                        .ok_or_else(|| format!("{at}: `{name}` must be a nonnegative integer"))
                })
                .transpose()
        };
        let (min_len, max_len) = (length("min_len")?, length("max_len")?);
        if min_len.zip(max_len).is_some_and(|(min, max)| min > max) {
            return Err(format!("{at}: `min_len` must be at most `max_len`"));
        }
        let label = text_of(map, &at, "label")?;
        let kind = match kind {
            "text" => Kind::Text {
                many: match map.get("lines").map(Value::as_str) {
                    None | Some(Some("one")) => false,
                    Some(Some("many")) => true,
                    Some(_) => return Err(format!("{at}: `lines` is `one` or `many`")),
                },
            },
            "number" => {
                let (min, max, step) = (
                    bound(map, &at, "min")?,
                    bound(map, &at, "max")?,
                    bound(map, &at, "step")?,
                );
                if step.is_some_and(|step| step <= 0.0) {
                    return Err(format!("{at}: `step` must be greater than 0"));
                }
                if let (Some(min), Some(max)) = (min, max)
                    && min > max
                {
                    return Err(format!("{at}: `min` must be at most `max`"));
                }
                Kind::Number { min, max, step }
            }
            "date" => {
                let time = flag(map, &at, "time")?;
                let format = if time {
                    "YYYY-MM-DDTHH:MM"
                } else {
                    "YYYY-MM-DD"
                };
                let edge = |name: &str| match map.get(name) {
                    None => Ok(None),
                    Some(Value::String(text)) if is_date(text, time) => Ok(Some(text.clone())),
                    Some(_) => Err(format!("{at}: `{name}` must be a date as {format}")),
                };
                let (min, max) = (edge("min")?, edge("max")?);
                if let (Some(min), Some(max)) = (&min, &max)
                    && min > max
                {
                    return Err(format!("{at}: `min` must be at most `max`"));
                }
                Kind::Date { time, min, max }
            }
            "check" => Kind::Check,
            _ => {
                let list = map
                    .get("options")
                    .ok_or_else(|| format!("{at}: `options` is missing"))?
                    .as_array()
                    .ok_or_else(|| format!("{at}: `options` must be a list"))?;
                if !(2..=50).contains(&list.len()) {
                    return Err(format!(
                        "{at}: `options` holds 2 to 50 options, not {}",
                        list.len()
                    ));
                }
                let mut options: Vec<(String, String)> = Vec::new();
                for (n, option) in list.iter().enumerate() {
                    let place = format!("{at}, option {}", n + 1);
                    let option = object(option, &place, &["label", "value"])?;
                    let label = text_of(option, &place, "label")?;
                    let value = match option.get("value") {
                        Some(Value::String(value)) if !value.is_empty() => value.clone(),
                        Some(_) => {
                            return Err(format!("{place}: `value` must be a non-empty string"));
                        }
                        None => return Err(format!("{place}: `value` is missing")),
                    };
                    if options.iter().any(|(_, seen)| *seen == value) {
                        return Err(format!(
                            "{at}: two options have value `{value}`: each value is unique in the field"
                        ));
                    }
                    options.push((label, value));
                }
                Kind::Pick {
                    options,
                    many: flag(map, &at, "many")?,
                }
            }
        };
        Ok(Field {
            key: Some(key),
            label,
            kind,
            required,
            show_when,
            min_len,
            max_len,
        })
    }

    /// Whether `value` is valid for the field, or why not.
    fn check(&self, value: &Value, at: &str) -> Result<(), String> {
        match &self.kind {
            Kind::Note(_) => Err(format!("{at} takes no value")),
            Kind::Text { .. } => match value {
                Value::String(text) if text.len() <= TEXT_MAX_BYTES => Ok(()),
                Value::String(text) => Err(format!(
                    "{at}: the text is {} bytes, more than {TEXT_MAX_BYTES}",
                    text.len()
                )),
                _ => Err(format!("{at}: the value must be a string")),
            },
            Kind::Number { min, max, step } => {
                let number = value
                    .as_f64()
                    .filter(|number| number.is_finite())
                    .ok_or_else(|| format!("{at}: the value must be a number"))?;
                if min.is_some_and(|min| number < min) || max.is_some_and(|max| number > max) {
                    let edge = |edge: &Option<f64>| edge.map_or("-".to_string(), |e| e.to_string());
                    return Err(format!(
                        "{at}: {number} is outside the bounds {} to {}",
                        edge(min),
                        edge(max)
                    ));
                }
                if let Some(step) = step {
                    let from = min.unwrap_or(0.0);
                    let quotient = (number - from) / step;
                    // Past 2^53 steps (or an overflowing quotient) a double
                    // cannot tell one grid point from the next: any value is on it.
                    let resolved = quotient.is_finite() && quotient.abs() < 9_007_199_254_740_992.0;
                    let steps = quotient.round();
                    if resolved && (number - from - steps * step).abs() > 1e-9 * step {
                        return Err(format!(
                            "{at}: {number} is not on the step {step} counted from {from}"
                        ));
                    }
                }
                Ok(())
            }
            Kind::Date { time, min, max } => {
                let format = if *time {
                    "YYYY-MM-DDTHH:MM"
                } else {
                    "YYYY-MM-DD"
                };
                let Some(text) = value.as_str().filter(|text| is_date(text, *time)) else {
                    return Err(format!("{at}: the value must be a date as {format}"));
                };
                let text = text.to_string();
                if min.as_ref().is_some_and(|min| text < *min)
                    || max.as_ref().is_some_and(|max| text > *max)
                {
                    return Err(format!(
                        "{at}: {text} is outside the bounds {} to {}",
                        min.as_deref().unwrap_or("-"),
                        max.as_deref().unwrap_or("-")
                    ));
                }
                Ok(())
            }
            Kind::Check => match value {
                Value::Bool(_) => Ok(()),
                _ => Err(format!("{at}: the value must be true or false")),
            },
            Kind::Pick { options, many } => {
                let known = |value: &Value| {
                    value
                        .as_str()
                        .is_some_and(|value| options.iter().any(|(_, v)| v == value))
                };
                match (many, value) {
                    (false, Value::Null) => Ok(()),
                    (false, value) if known(value) => Ok(()),
                    (false, _) => Err(format!(
                        "{at}: the value must be one option's value, or null"
                    )),
                    (true, Value::Array(list)) => {
                        if let Some(unknown) = list.iter().find(|value| !known(value)) {
                            return Err(format!("{at}: {unknown} is no option's value"));
                        }
                        for (n, value) in list.iter().enumerate() {
                            if list[..n].contains(value) {
                                return Err(format!("{at}: {value} is chosen twice"));
                            }
                        }
                        Ok(())
                    }
                    (true, _) => Err(format!("{at}: the value must be a list of options' values")),
                }
            }
        }
    }

    /// A value as the text form and an answer show it.
    fn shown(&self, value: &Value) -> String {
        let label_of = |value: &Value| match &self.kind {
            Kind::Pick { options, .. } => options
                .iter()
                .find(|(_, v)| Some(v.as_str()) == value.as_str())
                .map_or_else(|| value.to_string(), |(label, _)| label.clone()),
            _ => value.to_string(),
        };
        match (&self.kind, value) {
            (Kind::Pick { .. }, Value::Null) => "(none)".to_string(),
            (Kind::Pick { .. }, Value::Array(list)) if list.is_empty() => "(none)".to_string(),
            (Kind::Pick { .. }, Value::Array(list)) => {
                list.iter().map(label_of).collect::<Vec<_>>().join(", ")
            }
            (Kind::Pick { .. }, value) => label_of(value),
            (Kind::Check, Value::Bool(true)) => "yes".to_string(),
            (Kind::Check, _) => "no".to_string(),
            (_, Value::String(text)) if text.is_empty() => "(empty)".to_string(),
            (_, Value::String(text)) => text.clone(),
            (_, value) => value.to_string(),
        }
    }

    /// Whether `a` and `b` are the same value for the field: a number by
    /// its value, a `many` pick as a set.
    fn same(&self, a: &Value, b: &Value) -> bool {
        match (&self.kind, a, b) {
            (Kind::Number { .. }, a, b) => a.as_f64().zip(b.as_f64()).is_some_and(|(a, b)| a == b),
            (Kind::Pick { many: true, .. }, Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().all(|value| b.contains(value))
            }
            _ => a == b,
        }
    }
}

impl QuestionCard {
    /// The card file a role wrote, checked: its three keys and nothing else.
    pub fn parse_file(text: &str) -> Result<QuestionCard, String> {
        if text.len() > CARD_MAX_BYTES {
            return Err(format!(
                "the card is {} bytes, more than {CARD_MAX_BYTES}",
                text.len()
            ));
        }
        let value: Value =
            serde_json::from_str(text).map_err(|error| format!("the card is not JSON: {error}"))?;
        Self::parse(&value, false)
    }

    /// A stored card, `v` included.
    pub fn parse_stored(value: &Value) -> Result<QuestionCard, String> {
        Self::parse(value, true)
    }

    fn parse(value: &Value, stored: bool) -> Result<QuestionCard, String> {
        let keys: &[&str] = match stored {
            true => &["v", "fields", "buttons", "values"],
            false => &["fields", "buttons", "values"],
        };
        let map = object(value, "the card", keys)?;
        if stored && map.get("v").and_then(Value::as_u64) != Some(CARD_VERSION) {
            return Err(format!("the card's version is not {CARD_VERSION}"));
        }
        let list = |name: &str| {
            map.get(name)
                .ok_or_else(|| format!("the card: `{name}` is missing"))?
                .as_array()
                .ok_or_else(|| format!("the card: `{name}` must be a list"))
        };
        let raw = list("fields")?;
        if !(1..=30).contains(&raw.len()) {
            return Err(format!("the card holds 1 to 30 fields, not {}", raw.len()));
        }
        let mut fields: Vec<Field> = Vec::new();
        for (index, field) in raw.iter().enumerate() {
            let field = Field::parse(field, index)?;
            if let Some(key) = &field.key
                && fields.iter().any(|seen| seen.key.as_ref() == Some(key))
            {
                return Err(format!(
                    "two fields have key `{key}`: each key is unique in the card"
                ));
            }
            fields.push(field);
        }
        for field in &fields {
            let mut seen = std::collections::HashSet::new();
            let mut current = field;
            while let Some((key, _)) = &current.show_when {
                if !seen.insert(key) {
                    return Err(format!("{}: `show_when` has a cycle", field.named(0)));
                }
                current = fields
                    .iter()
                    .find(|f| f.key.as_ref() == Some(key))
                    .ok_or_else(|| {
                        format!(
                            "{}: `show_when` names unknown field `{key}`",
                            field.named(0)
                        )
                    })?;
            }
        }
        let raw = list("buttons")?;
        if !(1..=4).contains(&raw.len()) {
            return Err(format!("the card holds 1 to 4 buttons, not {}", raw.len()));
        }
        let mut buttons: Vec<Button> = Vec::new();
        let mut primary = 0;
        for (n, button) in raw.iter().enumerate() {
            let place = format!("button {}", n + 1);
            let map = object(button, &place, &["id", "label", "says", "primary"])?;
            let id = text_of(map, &place, "id")?;
            let at = format!("button `{id}`");
            if buttons.iter().any(|seen| seen.id == id) {
                return Err(format!(
                    "two buttons have id `{id}`: each id is unique in the card"
                ));
            }
            if flag(map, &at, "primary")? {
                primary += 1;
            }
            buttons.push(Button {
                label: text_of(map, &at, "label")?,
                says: text_of(map, &at, "says")?,
                id,
            });
        }
        if primary > 1 {
            return Err("at most one button has \"primary\": true".to_string());
        }
        let values = map
            .get("values")
            .ok_or("the card: `values` is missing")?
            .as_object()
            .ok_or("the card: `values` must be a JSON object")?
            .clone();
        let card = QuestionCard {
            fields,
            buttons,
            values,
        };
        card.check_values(&card.values, "the starting value of")?;
        Ok(card)
    }

    /// Whether `values` holds exactly the card's keys, each valid for its
    /// field.
    fn check_values(&self, values: &Map<String, Value>, what: &str) -> Result<(), String> {
        for (index, field) in self.fields.iter().enumerate() {
            let Some(key) = &field.key else { continue };
            let at = format!("{what} {}", field.named(index));
            if what == "the value of"
                && field.show_when.as_ref().is_some_and(|(other, expected)| {
                    let actual = values.get(other);
                    let source = self.fields.iter().find(|f| f.key.as_ref() == Some(other));
                    !actual
                        .zip(source)
                        .is_some_and(|(value, source)| source.same(value, expected))
                })
            {
                if values.contains_key(key) {
                    return Err(format!("{at}: hidden field must be omitted"));
                }
                continue;
            }
            let value = values.get(key).ok_or_else(|| {
                format!("values: `{key}` is missing: every field but a note takes a value")
            })?;
            field.check(value, &at)?;
            if what == "the value of" {
                let empty = match value {
                    Value::Null | Value::Bool(false) => true,
                    Value::String(s) => s.is_empty(),
                    Value::Array(a) => a.is_empty(),
                    _ => false,
                };
                if field.required && empty {
                    return Err(format!("{at}: required"));
                }
                if let Some(text) = value.as_str() {
                    let len = text.chars().count() as u64;
                    if field.min_len.is_some_and(|min| len < min)
                        || field.max_len.is_some_and(|max| len > max)
                    {
                        return Err(format!("{at}: text length is outside its bounds"));
                    }
                }
            }
        }
        if let Some(extra) = values.keys().find(|key| {
            !self
                .fields
                .iter()
                .any(|field| field.key.as_ref() == Some(key))
        }) {
            return Err(format!("values: `{extra}` is no field's key"));
        }
        Ok(())
    }

    /// The card as `posts.card` holds it: the file's keys with `v`.
    pub fn stored(&self, file: &Value) -> Value {
        let mut value = file.clone();
        if let Value::Object(map) = &mut value {
            map.insert("v".to_string(), json!(CARD_VERSION));
        }
        value
    }

    /// The text form: a note is its text, a field its label with its
    /// options and starting value, the buttons their labels in brackets.
    pub fn text_form(&self) -> String {
        let mut lines: Vec<String> = self
            .fields
            .iter()
            .map(|field| {
                let value = field
                    .key
                    .as_ref()
                    .and_then(|key| self.values.get(key))
                    .unwrap_or(&Value::Null);
                match &field.kind {
                    Kind::Note(text) => text.clone(),
                    Kind::Pick { options, many } => format!(
                        "{} ({} {}): {}",
                        field.label,
                        if *many { "any of:" } else { "one of:" },
                        options
                            .iter()
                            .map(|(label, _)| label.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                        field.shown(value)
                    ),
                    _ => format!("{}: {}", field.label, field.shown(value)),
                }
            })
            .collect();
        lines.push(
            self.buttons
                .iter()
                .map(|button| format!("[{}]", button.label))
                .collect::<Vec<_>>()
                .join(" "),
        );
        lines.join("\n")
    }

    /// The owner's press of button `source` with `values`, checked.
    pub fn answer(&self, source: &str, values: &Map<String, Value>) -> Result<CardAnswer, String> {
        let button = self
            .buttons
            .iter()
            .find(|button| button.id == source)
            .ok_or_else(|| format!("source `{source}` is no button of the card"))?;
        self.check_values(values, "the value of")?;
        let mut changed = Vec::new();
        let mut lines = vec![button.says.clone()];
        for field in &self.fields {
            let Some(key) = &field.key else { continue };
            let Some(given) = values.get(key) else {
                continue;
            };
            let start = &self.values[key];
            if !field.same(given, start) {
                changed.push(key.clone());
                lines.push(format!("{}: {}", field.label, field.shown(given)));
            }
        }
        Ok(CardAnswer {
            source: source.to_string(),
            values: values.clone(),
            changed,
            text: lines.join("\n"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The design's example card.
    pub fn example() -> Value {
        json!({
            "fields": [
                {"key": "day", "type": "date", "label": "Day"},
                {"key": "hosts", "type": "pick", "label": "Machines to restart", "many": true,
                 "options": [{"label": "The box", "value": "box"}, {"label": "The Mac", "value": "mac"}]},
                {"key": "note", "type": "text", "label": "Anything to keep running", "lines": "many"}
            ],
            "buttons": [
                {"id": "go", "label": "Schedule it", "says": "Schedule the maintenance window", "primary": true},
                {"id": "skip", "label": "Not this week", "says": "No maintenance window this week"}
            ],
            "values": {"day": "2026-12-10", "hosts": ["box", "mac"], "note": ""}
        })
    }

    fn refused(card: Value, names: &str) {
        let error = QuestionCard::parse_file(&card.to_string()).expect_err(&card.to_string());
        assert!(error.contains(names), "{error} should name {names}");
    }

    /// `card` with `field` as its only field and `value` its start.
    fn one(field: Value, value: Value) -> Value {
        json!({
            "fields": [field],
            "buttons": [{"id": "go", "label": "Go", "says": "Go"}],
            "values": {"f": value},
        })
    }

    #[test]
    fn the_example_is_a_card_and_its_answer_is_the_designs() {
        let card = QuestionCard::parse_file(&example().to_string()).unwrap();
        assert_eq!(
            card.text_form(),
            "Day: 2026-12-10\nMachines to restart (any of: The box, The Mac): The box, The Mac\n\
             Anything to keep running: (empty)\n[Schedule it] [Not this week]"
        );
        let values =
            json!({"day": "2026-12-10", "hosts": ["box"], "note": "the review lane on t-231"});
        let answer = card.answer("go", values.as_object().unwrap()).unwrap();
        assert_eq!(
            answer.text,
            "Schedule the maintenance window\nMachines to restart: The box\n\
             Anything to keep running: the review lane on t-231"
        );
        assert_eq!(
            answer.stored(false),
            json!({"source": "go", "values": values, "changed": ["hosts", "note"], "signed": false})
        );
        let stored = card.stored(&example());
        assert_eq!(stored["v"], 1);
        assert_eq!(QuestionCard::parse_stored(&stored).unwrap(), card);
        // A file does not carry `v`; a stored card must.
        refused(stored, "unknown key `v`");
        assert!(QuestionCard::parse_stored(&example()).is_err());
    }

    #[test]
    fn each_rule_of_the_format_refuses_and_names_the_field_or_key() {
        let mut card = example();
        card["extra"] = json!(1);
        refused(card, "unknown key `extra`");
        let mut card = example();
        card["fields"][0]["colour"] = json!("red");
        refused(card, "field `day`: unknown key `colour`");
        let mut card = example();
        card["buttons"][0]["icon"] = json!("x");
        refused(card, "button 1: unknown key `icon`");
        let mut card = example();
        card["fields"][1]["options"][0]["hint"] = json!("x");
        refused(card, "field `hosts`, option 1: unknown key `hint`");
        let mut card = example();
        card["fields"] = json!([]);
        refused(card, "1 to 30 fields");
        let mut card = example();
        card["fields"] = Value::Array(
            (0..31)
                .map(|n| json!({"key": format!("k{n}"), "type": "check", "label": "L"}))
                .collect(),
        );
        refused(card, "1 to 30 fields");
        let mut card = example();
        card["buttons"] = json!([]);
        refused(card, "1 to 4 buttons");
        let mut card = example();
        card["buttons"] = Value::Array(
            (0..5)
                .map(|n| json!({"id": format!("b{n}"), "label": "L", "says": "S"}))
                .collect(),
        );
        refused(card, "1 to 4 buttons");
        let mut card = example();
        card["buttons"][1]["id"] = json!("go");
        refused(card, "two buttons have id `go`");
        let mut card = example();
        card["buttons"][1]["primary"] = json!(true);
        refused(card, "at most one button");
        let mut card = example();
        card["buttons"][0].as_object_mut().unwrap().remove("says");
        refused(card, "button `go`: `says` is missing");
        let mut card = example();
        card["fields"][2]["key"] = json!("day");
        refused(card, "two fields have key `day`");
        let mut card = example();
        card["fields"][0]["key"] = json!("Day");
        refused(card, "key `Day` must be lowercase");
        let mut card = example();
        card["fields"][0].as_object_mut().unwrap().remove("label");
        refused(card, "field `day`: `label` is missing");
        let mut card = example();
        card["fields"][0]["type"] = json!("password");
        refused(card, "unknown type `password`");
        let mut card = example();
        card["fields"][0]["type"] = json!("image");
        refused(card, "unknown type `image`");
        // A note has no key.
        refused(
            json!({"fields": [{"type": "note", "text": "Hi", "key": "n"}],
                   "buttons": [{"id": "go", "label": "Go", "says": "Go"}], "values": {}}),
            "field 1 (note): unknown key `key`",
        );
        // Starting values: each field has one, each valid, and no other key.
        let mut card = example();
        card["values"].as_object_mut().unwrap().remove("note");
        refused(card, "values: `note` is missing");
        let mut card = example();
        card["values"]["other"] = json!(1);
        refused(card, "values: `other` is no field's key");
        let mut card = example();
        card["values"]["day"] = json!("10 December");
        refused(card, "the starting value of field `day`");
        // Size.
        let mut card = example();
        card["fields"][0]["label"] = json!("x".repeat(CARD_MAX_BYTES));
        refused(card, "more than 16384");
        // Not JSON, and not an object.
        assert!(
            QuestionCard::parse_file("[]")
                .unwrap_err()
                .contains("JSON object")
        );
        assert!(
            QuestionCard::parse_file("{")
                .unwrap_err()
                .contains("not JSON")
        );
    }

    #[test]
    fn each_field_type_takes_its_values_and_refuses_others() {
        let ok = |field: Value, value: Value| {
            QuestionCard::parse_file(&one(field.clone(), value.clone()).to_string())
                .unwrap_or_else(|error| panic!("{field} {value}: {error}"));
        };
        let bad = |field: Value, value: Value, names: &str| refused(one(field, value), names);
        let text = json!({"key": "f", "type": "text", "label": "T"});
        ok(text.clone(), json!(""));
        ok(text.clone(), json!("x".repeat(TEXT_MAX_BYTES)));
        bad(
            text.clone(),
            json!("x".repeat(TEXT_MAX_BYTES + 1)),
            "field `f`",
        );
        bad(
            text.clone(),
            json!(3),
            "field `f`: the value must be a string",
        );
        bad(
            json!({"key": "f", "type": "text", "label": "T", "lines": "two"}),
            json!(""),
            "`lines`",
        );

        let number =
            json!({"key": "f", "type": "number", "label": "N", "min": 1, "max": 10, "step": 0.5});
        ok(number.clone(), json!(1.5));
        ok(number.clone(), json!(10));
        ok(
            json!({"key": "f", "type": "number", "label": "N", "step": 0.1}),
            json!(0.3),
        );
        bad(number.clone(), json!(1.2), "not on the step");
        // A step too small for the quotient to be finite puts every value on the grid.
        ok(
            json!({"key": "f", "type": "number", "label": "N", "step": 1e-310}),
            json!(1),
        );
        bad(number.clone(), json!(11), "outside the bounds");
        bad(number.clone(), json!("3"), "must be a number");
        bad(
            json!({"key": "f", "type": "number", "label": "N", "step": 0}),
            json!(0),
            "`step` must be greater than 0",
        );
        bad(
            json!({"key": "f", "type": "number", "label": "N", "min": 5, "max": 1}),
            json!(3),
            "`min` must be at most `max`",
        );

        let date = json!({"key": "f", "type": "date", "label": "D", "min": "2026-01-01", "max": "2026-12-31"});
        ok(date.clone(), json!("2026-02-28"));
        bad(date.clone(), json!("2026-02-29"), "must be a date");
        bad(date.clone(), json!("2027-01-01"), "outside the bounds");
        bad(date.clone(), json!("2026-03-01T10:00"), "must be a date");
        ok(
            json!({"key": "f", "type": "date", "label": "D", "time": true}),
            json!("2026-03-01T10:00"),
        );
        bad(
            json!({"key": "f", "type": "date", "label": "D", "time": true}),
            json!("2026-03-01T24:00"),
            "must be a date",
        );
        bad(
            json!({"key": "f", "type": "date", "label": "D", "min": "2026-01-01T10:00"}),
            json!("2026-03-01"),
            "`min` must be a date",
        );
        bad(
            json!({"key": "f", "type": "date", "label": "D", "min": "2026-02-01", "max": "2026-01-01"}),
            json!("2026-01-15"),
            "`min` must be at most `max`",
        );

        let check = json!({"key": "f", "type": "check", "label": "C"});
        ok(check.clone(), json!(true));
        bad(check, json!("yes"), "true or false");

        let options = json!([{"label": "A", "value": "a"}, {"label": "B", "value": "b"}]);
        let pick = json!({"key": "f", "type": "pick", "label": "P", "options": options});
        ok(pick.clone(), json!(null));
        ok(pick.clone(), json!("a"));
        bad(pick.clone(), json!("c"), "one option's value");
        bad(pick.clone(), json!(["a"]), "one option's value");
        let many =
            json!({"key": "f", "type": "pick", "label": "P", "options": options, "many": true});
        ok(many.clone(), json!([]));
        ok(many.clone(), json!(["b", "a"]));
        bad(many.clone(), json!(["a", "a"]), "chosen twice");
        bad(many.clone(), json!(["c"]), "no option's value");
        bad(many, json!("a"), "a list of options' values");
        bad(
            json!({"key": "f", "type": "pick", "label": "P", "options": [{"label": "A", "value": "a"}]}),
            json!(null),
            "2 to 50 options",
        );
        bad(
            json!({"key": "f", "type": "pick", "label": "P", "options": [{"label": "A", "value": "a"}, {"label": "B", "value": "a"}]}),
            json!(null),
            "two options have value `a`",
        );
        // Labels may repeat.
        ok(
            json!({"key": "f", "type": "pick", "label": "P", "options": [{"label": "A", "value": "a"}, {"label": "A", "value": "b"}]}),
            json!(null),
        );
    }

    #[test]
    fn conditional_required_and_length_rules_are_checked_on_answers() {
        let value = json!({
            "fields": [
                {"type":"check","key":"more","label":"More"},
                {"type":"text","key":"reason","label":"Reason","required":true,"min_len":2,"max_len":3,
                 "show_when":{"field":"more","equals":true}}
            ],
            "buttons":[{"id":"go","label":"Go","says":"Go"}],
            "values":{"more":false,"reason":""}
        });
        let card = QuestionCard::parse_file(&value.to_string()).unwrap();
        let values = |v: Value| v.as_object().unwrap().clone();
        assert!(card.answer("go", &values(json!({"more":false}))).is_ok());
        assert!(
            card.answer("go", &values(json!({"more":false,"reason":"ok"})))
                .unwrap_err()
                .contains("reason")
        );
        for reason in ["", "a", "abcd"] {
            assert!(
                card.answer("go", &values(json!({"more":true,"reason":reason})))
                    .unwrap_err()
                    .contains("reason")
            );
        }
        assert!(
            card.answer("go", &values(json!({"more":true,"reason":"éé"})))
                .is_ok()
        );
        let mut bad = value.clone();
        bad["fields"][1]["show_when"]["field"] = json!("missing");
        assert!(
            QuestionCard::parse_file(&bad.to_string())
                .unwrap_err()
                .contains("reason")
        );
        bad = value.clone();
        bad["fields"][1]["min_len"] = json!(4);
        assert!(
            QuestionCard::parse_file(&bad.to_string())
                .unwrap_err()
                .contains("reason")
        );
        bad = value;
        bad["fields"][0]["show_when"] = json!({"field":"reason","equals":"ok"});
        assert!(
            QuestionCard::parse_file(&bad.to_string())
                .unwrap_err()
                .contains("cycle")
        );
    }

    #[test]
    fn conditions_compare_numbers_and_multiple_selections_by_value() {
        let mut value = json!({
            "fields": [
                {"type":"number","key":"n","label":"Number"},
                {"type":"pick","key":"p","label":"Pick","many":true,
                 "options":[{"label":"A","value":"a"},{"label":"B","value":"b"}]},
                {"type":"text","key":"x","label":"X","show_when":{"field":"n","equals":1.0}},
                {"type":"text","key":"y","label":"Y","show_when":{"field":"p","equals":["a","b"]}}
            ],
            "buttons":[{"id":"go","label":"Go","says":"Go"}],
            "values":{"n":1.0,"p":["a","b"],"x":"","y":""}
        });
        let answer = json!({"n":1,"p":["b","a"],"x":"x","y":"y"});
        let card = QuestionCard::parse_file(&value.to_string()).unwrap();
        assert!(card.answer("go", answer.as_object().unwrap()).is_ok());
        value["fields"][2]["show_when"]["equals"] = json!(1);
        let card = QuestionCard::parse_file(&value.to_string()).unwrap();
        let answer = json!({"n":1.0,"p":["a","b"],"x":"x","y":"y"});
        assert!(card.answer("go", answer.as_object().unwrap()).is_ok());
        let answer = json!({"n":2,"p":["a"],"x":"x","y":"y"});
        assert!(
            card.answer("go", answer.as_object().unwrap())
                .unwrap_err()
                .contains("hidden")
        );
    }

    #[test]
    fn required_is_independent_of_length_and_invalid_properties_are_refused() {
        let options = json!([{"label":"A","value":"a"},{"label":"B","value":"b"}]);
        for (field, empty) in [
            (
                json!({"key":"f","type":"text","label":"T","required":true}),
                json!(""),
            ),
            (
                json!({"key":"f","type":"check","label":"C","required":true}),
                json!(false),
            ),
            (
                json!({"key":"f","type":"pick","label":"P","required":true,"options":options}),
                json!(null),
            ),
            (
                json!({"key":"f","type":"pick","label":"P","required":true,"many":true,"options":options}),
                json!([]),
            ),
        ] {
            let card = QuestionCard::parse_file(&one(field, empty.clone()).to_string()).unwrap();
            let values = json!({"f":empty});
            let error = card.answer("go", values.as_object().unwrap()).unwrap_err();
            assert!(
                error.contains("field `f`") && error.contains("required"),
                "{error}"
            );
        }
        for (property, invalid) in [
            ("required", json!("yes")),
            ("show_when", json!(false)),
            ("show_when", json!({"field":"f"})),
            ("show_when", json!({"equals":true})),
            ("show_when", json!({"field":"f","equals":true,"extra":1})),
            ("min_len", json!(-1)),
            ("min_len", json!(1.5)),
            ("max_len", json!(-1)),
            ("max_len", json!(1.5)),
        ] {
            let mut field = json!({"key":"f","type":"text","label":"T"});
            field[property] = invalid;
            refused(one(field, json!("")), "field `f`");
        }
        for property in ["min_len", "max_len"] {
            let mut field = json!({"key":"f","type":"check","label":"C"});
            field[property] = json!(1);
            refused(one(field, json!(false)), "field `f`");
        }
    }

    #[test]
    fn an_answer_names_a_button_and_sends_exactly_the_cards_keys() {
        let card = QuestionCard::parse_file(&example().to_string()).unwrap();
        let start = example()["values"].as_object().unwrap().clone();
        assert!(
            card.answer("nope", &start)
                .unwrap_err()
                .contains("source `nope`")
        );
        let mut less = start.clone();
        less.remove("note");
        assert!(
            card.answer("go", &less)
                .unwrap_err()
                .contains("`note` is missing")
        );
        let mut more = start.clone();
        more.insert("x".into(), json!(1));
        assert!(
            card.answer("go", &more)
                .unwrap_err()
                .contains("`x` is no field's key")
        );
        // The same values in another order change nothing.
        let mut turned = start.clone();
        turned.insert("hosts".into(), json!(["mac", "box"]));
        let answer = card.answer("skip", &turned).unwrap();
        assert_eq!(answer.changed, Vec::<String>::new());
        assert_eq!(answer.text, "No maintenance window this week");
    }
}
