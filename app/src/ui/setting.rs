//! One operating setting (D-326-1), edited with the control its `input` names (console-api.md,
//! Settings, "How a value is edited"): a whole number with its unit and a stepper, bytes with a
//! unit menu, an ordered list of models, a menu of models or roles, or a switch per file kind.
//! Each holds the value within its bound, so the bound is never refused from here; the bound's
//! words stay under the control. A required "why", Set, and "Use the default" when it is set. The
//! console's refusal shows under the control in its own words.
//!
//! A number, bytes, one model and one role are held on their rows of a section (`section.rs`),
//! and the rest on a screen of their own. Both draw the same control: a row's keys end in the
//! setting's key, and its events go to that row.

use rune::{El, InputMode, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Kit, Menu, MenuItem, SortableItem, SortableList, SortableMove,
    SortableState, Switch, TextInput,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

use super::settings::{self, note};
use super::{Device, Fit, Screen, State, icons};
use crate::client::picture::WriteError;
use crate::client::settings::{self as client, Choice, Input, Operating, Settings as Read};

/// The byte units the menu offers, as the app writes sizes elsewhere (`settings::size`).
const UNITS: [(&str, u64); 3] = [("KB", 1 << 10), ("MB", 1 << 20), ("GB", 1 << 30)];

pub(crate) struct Setting {
    pub(crate) op: Operating,
    /// The number typed, for `int` and `bytes`.
    pub(crate) value: TextEdit,
    /// The unit of `value` for `bytes`: an index into `UNITS`.
    pub(crate) unit: usize,
    /// The models in order for `models`, the kinds switched on for `kinds`, the roles for `role`
    /// (the first takes the alert, the rest get copies).
    pub(crate) list: Vec<String>,
    /// The one picked for `model` (none is `None`).
    pub(crate) one: Option<String>,
    /// For `model`: the value read when the menu cannot show it, a fallback list of several or
    /// tiers. It stays what is sent until the owner picks a model or None.
    kept: Option<Value>,
    /// The owner has picked from the `model` menu since the value was read.
    picked: bool,
    sortable: SortableState,
    /// The menu of units, models to add, or choices is open.
    pub(crate) menu: bool,
    pub(crate) why: TextEdit,
    pub(crate) busy: bool,
    /// The console's refusal, in its words.
    pub(crate) refused: Option<String>,
    /// What the last write came to, when it was done.
    pub(crate) line: Option<String>,
    /// The value a write that was done sent: the next read of the setting replaces the editor's
    /// value with the one now in force, unless the owner has changed it since.
    reload: Option<Value>,
    /// The value sent by the write in flight.
    sent: Option<Value>,
    /// Held on its row of a section, not on a screen of its own.
    row: bool,
    /// What the control held when it last showed the value read, which a row is changed from.
    start: Held,
    /// A write was done: the next read replaces a row's value, even one equal to the last.
    stale: bool,
}

/// What a control holds: the text, the unit, the list, the one picked, and whether it was.
type Held = (String, usize, Vec<String>, Option<String>, bool);

/// Who an event of a control is for: the editor on top (`None`), or a row by its key.
type Target = Option<String>;

impl Setting {
    pub(crate) fn new(op: &Operating) -> Setting {
        let mut s = Setting {
            op: op.clone(),
            value: TextEdit::default(),
            unit: 0,
            list: Vec::new(),
            one: None,
            kept: None,
            picked: false,
            sortable: SortableState::new(),
            menu: false,
            why: TextEdit::default(),
            busy: false,
            refused: None,
            line: None,
            reload: None,
            sent: None,
            row: false,
            start: Held::default(),
            stale: false,
        };
        s.reset();
        s
    }

    /// The setting as held on its row, when its `input` is one a row takes.
    pub(super) fn on_row(op: &Operating) -> Option<Setting> {
        let takes = matches!(
            op.input,
            Some(
                Input::Int { .. }
                    | Input::Bytes { .. }
                    | Input::Model { .. }
                    | Input::Role { many: false, .. }
            )
        );
        takes.then(|| Setting {
            row: true,
            ..Setting::new(op)
        })
    }

    /// Puts the value read back in the control, as what a change is made from.
    fn reset(&mut self) {
        self.show(&self.op.value.clone());
        self.start = self.now();
        self.stale = false;
    }

    fn now(&self) -> Held {
        (
            self.value.text.clone(),
            self.unit,
            self.list.clone(),
            self.one.clone(),
            self.picked,
        )
    }

    /// Whether it holds what was not sent, or what is being sent.
    pub(super) fn unsent(&self) -> bool {
        self.busy || self.now() != self.start || !self.why.text.trim().is_empty()
    }

    /// Puts the value read back and drops what was typed and said.
    pub(super) fn cancel(&mut self) {
        self.reset();
        self.why = TextEdit::default();
        self.refused = None;
        self.line = None;
        self.menu = false;
    }

    /// A control's key: a row's ends in the setting's, as several are drawn at once.
    pub(super) fn id(&self, base: &str) -> String {
        match self.row {
            true => format!("{base}-{}", self.op.key),
            false => base.to_owned(),
        }
    }

    fn target(&self) -> Target {
        self.row.then(|| self.op.key.clone())
    }

    /// Puts `value` in the control.
    fn show(&mut self, value: &Value) {
        let names = |v: &Value| match v {
            Value::Array(v) => v
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        match &self.op.input {
            Some(Input::Int { .. }) => self.value = TextEdit::new(client::typed(value)),
            Some(Input::Bytes { max, .. }) => {
                let (typed, unit) = bytes_shown(value.as_u64().unwrap_or(0), *max);
                self.value = TextEdit::new(typed);
                self.unit = unit;
            }
            Some(Input::Models { .. } | Input::Kinds { .. }) => self.list = names(value),
            Some(Input::Model { .. }) => {
                self.picked = false;
                self.kept = match value {
                    // One model or none the menu shows; several, or tiers (a string), it cannot.
                    Value::Array(v) if v.len() <= 1 => None,
                    value => Some(value.clone()),
                };
                self.one = names(value)
                    .into_iter()
                    .next()
                    .filter(|_| self.kept.is_none());
            }
            Some(Input::Role { .. }) => {
                self.list = match value {
                    Value::String(role) => vec![role.clone()],
                    value => names(value),
                }
            }
            None => {}
        }
    }

    /// The value the control holds, held within its bound, as the console takes it.
    fn held(&self) -> Result<Value, String> {
        match &self.op.input {
            Some(Input::Int { min, max, off, .. }) => {
                let n: i64 = self
                    .value
                    .text
                    .trim()
                    .parse()
                    .map_err(|_| "Type a whole number".to_owned())?;
                Ok(json!(held_int(n, *min, *max, *off)))
            }
            Some(Input::Bytes { min, max }) => {
                let typed = self.value.text.trim();
                // The value read, shown rounded, goes back as it was read, when it is in bound: a
                // file may hold one that is not.
                if let Some(n) = self.op.value.as_u64().filter(|n| (*min..=*max).contains(n))
                    && bytes_shown(n, *max) == (typed.to_owned(), self.unit)
                {
                    return Ok(json!(n));
                }
                let x: f64 = typed
                    .parse()
                    .ok()
                    .filter(|x: &f64| x.is_finite() && *x >= 0.0)
                    .ok_or("Type a number")?;
                let n = (x * UNITS[self.unit].1 as f64).round() as u64;
                Ok(json!(n.clamp(*min, *max)))
            }
            Some(Input::Models { .. }) if !self.family_holds(&self.list) => Err(
                "Keep a model whose family no author model shares, in every review list".to_owned(),
            ),
            Some(Input::Models { .. } | Input::Kinds { .. }) => Ok(json!(self.list)),
            Some(Input::Model { .. }) => match (&self.kept, self.picked) {
                (Some(Value::Array(kept)), false) => Ok(json!(kept)),
                (Some(_), false) => Err("Pick a model, or None, to replace its tiers".to_owned()),
                _ => Ok(json!(self.one.iter().collect::<Vec<_>>())),
            },
            // One role goes as its name, more as the list.
            Some(Input::Role { .. }) => match self.list.as_slice() {
                [] => Err("Pick a role".to_owned()),
                [one] => Ok(json!(one)),
                many => Ok(json!(many)),
            },
            None => Err("This yardd gives no way to edit it here".to_owned()),
        }
    }

    /// Whether `list` may stand as this setting's models under the family rule: the file keeps a
    /// reviewer family outside the authors'. A model whose family is not given counts as its own.
    fn family_holds(&self, list: &[String]) -> bool {
        let Some(Input::Models {
            choices,
            family: Some(rule),
        }) = &self.op.input
        else {
            return true;
        };
        let families: Vec<String> = list
            .iter()
            .map(|name| {
                choices
                    .iter()
                    .find(|c| c.name == *name)
                    .and_then(|c| c.family.clone())
                    .unwrap_or_else(|| name.clone())
            })
            .collect();
        rule.allows(&families)
    }

    /// What Settings read again: the setting's row as it is now. Who holds it and its default
    /// follow it at once; the value is replaced only after a write of this screen, never under
    /// the owner's hand.
    pub(super) fn refresh(&mut self, read: Option<&Read>) {
        let Some(op) = read.and_then(|r| r.operating.iter().find(|o| o.key == self.op.key)) else {
            return;
        };
        let reload = self
            .reload
            .take()
            .filter(|sent| self.held().as_ref() == Ok(sent));
        let moved = self.op.value != op.value;
        self.op = op.clone();
        if self.row {
            if !self.unsent() && (moved || self.stale) {
                self.reset();
            } else if moved {
                // What is held stays; whether it is a change is judged against this read.
                self.start = Setting::new(&self.op).start;
            }
        } else if reload.is_some() {
            self.show(&op.value.clone());
        }
    }
}

fn clamp(n: i64, min: i64, max: Option<i64>) -> i64 {
    max.map_or(n, |max| n.min(max)).max(min)
}

/// `n` held within the bound; with `off`, 0 or less is 0 (off) and anything else is at least
/// `min`.
fn held_int(n: i64, min: i64, max: Option<i64>, off: bool) -> i64 {
    match off && n <= 0 {
        true => 0,
        false => clamp(n, min, max),
    }
}

/// The units a value up to `max` can use: none larger than the value it may reach.
fn offered(max: u64) -> impl Iterator<Item = (usize, &'static str)> {
    UNITS
        .iter()
        .enumerate()
        .filter(move |(i, (_, unit))| *i == 0 || *unit <= max)
        .map(|(i, (name, _))| (i, *name))
}

/// `n` bytes as typed: in the largest unit offered that it reaches, to two places at most.
fn bytes_shown(n: u64, max: u64) -> (String, usize) {
    let unit = offered(max)
        .map(|(i, _)| i)
        .filter(|i| n >= UNITS[*i].1)
        .last()
        .unwrap_or(0);
    let typed = format!("{:.2}", n as f64 / UNITS[unit].1 as f64);
    let typed = typed.trim_end_matches('0').trim_end_matches('.').to_owned();
    (typed, unit)
}

fn find(st: &mut State) -> Option<&mut Setting> {
    held_by(st, &None)
}

/// The setting `to` names, on the screen on top.
fn held_by<'a>(st: &'a mut State, to: &Target) -> Option<&'a mut Setting> {
    match (st.top_mut(), to) {
        (Screen::Setting(s), None) => Some(s),
        (Screen::Section(s), Some(key)) => s.row(key),
        _ => None,
    }
}

/// The setting `to` names, to change it: a row opens, unless another holds an unsent change.
fn change<'a>(st: &'a mut State, to: &Target) -> Option<&'a mut Setting> {
    match (st.top_mut(), to) {
        (Screen::Setting(s), None) => Some(s),
        (Screen::Section(s), Some(key)) => s.change(key),
        _ => None,
    }
}

/// Sends the value the control holds, or with `clear` the file's value, with the why typed.
fn write(st: &mut State, to: &Target, clear: bool) {
    let Some(s) = held_by(st, to) else {
        return;
    };
    if s.busy {
        return;
    }
    let why = s.why.text.trim().to_owned();
    if why.is_empty() {
        s.refused = Some("Say why you are changing it".into());
        return;
    }
    let value = match clear {
        true => Value::Null,
        false => match s.held() {
            Ok(value) => value,
            Err(words) => {
                s.refused = Some(words);
                return;
            }
        },
    };
    if !clear {
        // A number past its bound goes as the bound, and shows so.
        s.show(&value);
    }
    s.busy = true;
    s.refused = None;
    s.line = Some("Sending".into());
    // A clear is done when the control holds the value read; a set, when it holds the one sent.
    s.sent = match clear {
        true => s.held().ok(),
        false => Some(value.clone()),
    };
    let key = s.op.key.clone();
    settings::send(
        st,
        move |f, o| match clear {
            true => client::clear(f, o, &key, &why),
            false => client::set(f, o, &key, &value, &why),
        },
        landed,
    );
}

fn landed(screen: &mut Screen, answer: Result<String, WriteError>) {
    match screen {
        Screen::Setting(s) => {
            s.answered(answer);
        }
        Screen::Section(s) => s.answered(answer),
        _ => {}
    }
}

impl Setting {
    /// What the write in flight came to. Returns whether it was done.
    pub(super) fn answered(&mut self, answer: Result<String, WriteError>) -> bool {
        self.busy = false;
        let done = answer.is_ok();
        match answer {
            Err(WriteError::Refused(words)) => {
                self.refused = Some(words);
                self.line = None;
            }
            answer => {
                if done {
                    self.reload = self.sent.take();
                    self.why = TextEdit::default();
                    self.start = self.now();
                    self.stale = true;
                }
                self.line = Some(settings::said(answer, "Done"));
            }
        }
        done
    }
}

/// The stepper: `by` steps from the number typed, or from the value read when none is.
fn step(st: &mut State, to: &Target, by: i64) {
    let Some(s) = change(st, to) else {
        return;
    };
    let Some(Input::Int {
        min,
        max,
        unit,
        off,
    }) = &s.op.input
    else {
        return;
    };
    let size = if unit == "seconds" { 60 } else { 1 };
    let from = s
        .value
        .text
        .trim()
        .parse()
        .ok()
        .or(s.op.value.as_i64())
        .unwrap_or(*min);
    let next = from.saturating_add(by * size);
    // Off sits one step under `min`: down from `min` is off, up from off is `min`.
    let next = match *off && next < *min {
        true if by < 0 => 0,
        true => *min,
        false => clamp(next, *min, *max),
    };
    s.value = TextEdit::new(next.to_string());
}

/// A model's name as shown: its `display`, or the name when the pool does not hold it.
fn display<'a>(choices: &'a [Choice], name: &'a str) -> &'a str {
    choices
        .iter()
        .find(|c| c.name == name)
        .map_or(name, |c| c.display.as_str())
}

fn menu_trigger(s: &Setting, label: String, key: &str, disabled: bool, k: &Kit) -> El {
    let to = s.target();
    let press = |b: Button| {
        b.disabled(disabled).on_press(move |st: &mut State| {
            if let Some(s) = change(st, &to) {
                s.menu = !s.menu;
            }
        })
    };
    // On a row a long name wraps: the control's column is narrow.
    let button = match s.row {
        true => crate::ui::wrapping(label, k, press).w_full(),
        false => press(Button::new(label)).build(k),
    }
    .key(s.id(key));
    let trigger = Menu::new(s.id("setting-menu"))
        .trigger(button)
        .open(false)
        .build_trigger(k);
    match s.row {
        true => trigger.w_full().min_w(0.0),
        false => trigger,
    }
}

/// The control the setting's `input` names. `names` are the roles' display names, for a row.
pub(super) fn control(s: &Setting, names: &BTreeMap<String, String>, k: &Kit) -> El {
    let number = |mode: InputMode| {
        let to = s.target();
        let mut input = TextInput::new(&s.value)
            .selection_color(crate::ui::theme::selection(k))
            .label(match s.row {
                true => format!("Value of {}", s.op.key),
                false => "Value".to_owned(),
            })
            // Within the row's 232 point column at the largest text.
            .width(s.row.then(|| (72.0 * k.text_scale()).min(220.0)))
            .invalid(s.refused.is_some())
            .read_only(s.busy)
            .input_mode(mode)
            // Rune may ask after the screen has gone (t-1177): the event is dropped.
            .on_edit_opt(move |st: &mut State| held_by(st, &to).map(|s| &mut s.value));
        if let Some(key) = s.target() {
            input = input.on_change(move |st: &mut State, _| {
                if let Screen::Section(s) = st.top_mut() {
                    s.typed(&key);
                }
            });
        }
        let input = input.build(k).key(s.id("setting-value"));
        match s.row {
            true => input,
            false => input.grow(1.0),
        }
    };
    let held = |e: El| row().w_full().flex_wrap().gap(8.0).center_y().child(e);
    match &s.op.input {
        Some(Input::Int { unit, .. }) => {
            let mut out = held(number(InputMode::Numeric));
            if unit != "count" {
                let unit = if unit == "percent" {
                    "%"
                } else {
                    unit.as_str()
                };
                out = out.child(
                    text(unit)
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .key(s.id("setting-unit")),
                );
            }
            let stepper = |svg, name: &str, key: &str, by: i64| {
                let to = s.target();
                let name = match s.row {
                    true => format!("{name} of {}", s.op.key),
                    false => name.to_owned(),
                };
                icons::glyph(svg, &name)
                    .disabled(s.busy)
                    .on_press(move |st: &mut State| step(st, &to, by))
                    .build(k)
                    .key(s.id(key))
            };
            let less = stepper(&icons::MINUS, "Less", "setting-less", -1);
            let more = stepper(&icons::PLUS, "More", "setting-more", 1);
            match s.row {
                // On a row the two wrap together.
                true => out.child(row().child(less).child(more)),
                false => out.child(less).child(more),
            }
        }
        Some(Input::Bytes { .. }) => held(number(InputMode::Decimal)).child(menu_trigger(
            s,
            UNITS[s.unit].0.to_owned(),
            "setting-unit",
            s.busy,
            k,
        )),
        Some(Input::Models { choices, .. }) => {
            let last = s.list.len() == 1;
            let items = s.list.iter().map(|name| {
                let shown = display(choices, name).to_owned();
                // A model whose removal would leave the family rule unmet stays.
                let kept = s
                    .list
                    .iter()
                    .filter(|n| *n != name)
                    .cloned()
                    .collect::<Vec<_>>();
                let remove = Button::new("Remove")
                    .variant(ButtonVariant::Ghost)
                    .disabled(s.busy || last || !s.family_holds(&kept))
                    .on_press({
                        let name = name.clone();
                        move |st: &mut State| {
                            if let Some(s) = find(st) {
                                s.list.retain(|n| *n != name);
                            }
                        }
                    })
                    .build(k)
                    .key(format!("setting-remove-{name}"))
                    .label(format!("Remove {shown}"));
                // The handle is a 44 point target, the mark drawn at its size in the middle.
                let grip = row()
                    .min_w(icons::TARGET)
                    .min_h(icons::TARGET)
                    .center()
                    .child(super::icons::mark(
                        &super::icons::GRIP,
                        k.ty.ui.size,
                        k.c.text_muted,
                    ));
                let words = text(shown.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .fit(k)
                    .min_w(0.0)
                    .grow(1.0);
                SortableItem::with_handle(name.clone(), shown.clone(), move |handle| {
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(handle.bind(grip.label(format!("Move {shown}"))))
                        .child(words)
                        .child(remove)
                })
            });
            let list = SortableList::new("setting-models")
                .label("Models, in order")
                .items(items.collect::<Vec<_>>())
                .state(&s.sortable, |st: &mut State| match st.top_mut() {
                    Screen::Setting(s) => &mut s.sortable,
                    _ => unreachable!("the list is drawn only on its screen"),
                })
                .on_move(|st: &mut State, mv: SortableMove| {
                    if let Some(s) = find(st)
                        && mv.from_index < s.list.len()
                    {
                        let name = s.list.remove(mv.from_index);
                        s.list.insert(mv.to_index.min(s.list.len()), name);
                    }
                })
                .scrollable(false)
                .build(k);
            let left = choices.iter().any(|c| addable(s, &c.name));
            col().w_full().gap(8.0).child(list).child(menu_trigger(
                s,
                "Add a model".into(),
                "setting-add",
                s.busy || !left,
                k,
            ))
        }
        Some(Input::Model { choices }) => {
            let shown = match (&s.kept, s.picked) {
                (Some(Value::Array(kept)), false) => kept
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|n| display(choices, n))
                    .collect::<Vec<_>>()
                    .join(", "),
                (Some(_), false) => "Tiered models".to_owned(),
                _ => s
                    .one
                    .as_deref()
                    .map_or("None", |n| display(choices, n))
                    .to_owned(),
            };
            held(menu_trigger(s, shown, "setting-choice", s.busy, k))
        }
        Some(Input::Role { .. }) => {
            let shown = match s.list.is_empty() {
                true => "Pick a role".to_owned(),
                false => s
                    .list
                    .iter()
                    .map(|r| names.get(r).unwrap_or(r).as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            held(menu_trigger(s, shown, "setting-choice", s.busy, k))
        }
        Some(Input::Kinds { choices }) => {
            let mut out = col().w_full().gap(4.0);
            for kind in choices {
                let on = s.list.contains(kind);
                let held = kind.clone();
                out = out.child(
                    Switch::new(on)
                        .label(kind.clone())
                        .on_toggle(move |st: &mut State| toggle(st, &held))
                        .build(k)
                        .key(format!("setting-kind-{kind}")),
                );
            }
            out
        }
        None => col()
            .w_full()
            .gap(4.0)
            .child(
                text(client::typed(&s.op.value))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap()
                    .key("setting-value"),
            )
            .child(
                text("This yardd gives no way to edit it here")
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap(),
            ),
    }
}

/// Whether the model `name` may be added to the list: not in it, and the family rule holds with it.
fn addable(s: &Setting, name: &str) -> bool {
    !s.list.iter().any(|n| n == name)
        && s.family_holds(&[s.list.clone(), vec![name.to_owned()]].concat())
}

/// Turns the role `role` on or off in the list of roles, in the order picked; the last one on
/// stays on. The menu stays open for the next.
fn toggle_role(st: &mut State, role: &str) {
    let Some(s) = find(st) else {
        return;
    };
    match s.list.iter().position(|r| r == role) {
        Some(_) if s.list.len() == 1 => {}
        Some(at) => {
            s.list.remove(at);
        }
        None => s.list.push(role.to_owned()),
    }
}

/// Turns `kind` on or off, in the order the choices give; the last one on stays on.
fn toggle(st: &mut State, kind: &str) {
    let Some(s) = find(st) else {
        return;
    };
    let Some(Input::Kinds { choices }) = &s.op.input else {
        return;
    };
    let on = s.list.iter().any(|k| k == kind);
    if on && s.list.len() == 1 {
        return;
    }
    s.list = choices
        .iter()
        .filter(|c| match *c == kind {
            true => !on,
            false => s.list.contains(c),
        })
        .cloned()
        .collect();
}

/// Sets what the menu picked and closes it.
fn pick(st: &mut State, to: &Target, f: impl FnOnce(&mut Setting)) {
    if let Some(s) = change(st, to) {
        f(s);
        s.menu = false;
    }
}

/// The open menu over the setting: units, models to add, or the choices.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let none = BTreeMap::new();
    let Some((s, names)) = st
        .open()
        .filter_map(|s| match s {
            Screen::Setting(s) => Some(Some((s, &none))),
            Screen::Section(s) => Some(s.menu()),
            _ => None,
        })
        .last()
        .flatten()
        .filter(|(s, _)| s.menu)
    else {
        return;
    };
    let to = s.target();
    let close = to.clone();
    let mut menu = Menu::new(s.id("setting-menu"))
        .open(true)
        .on_close(move |st: &mut State| {
            if let Some(s) = held_by(st, &close) {
                s.menu = false;
            }
        });
    let item = |label: &str, key: String, checked: bool, f: Box<dyn Fn(&mut Setting)>| {
        let to = to.clone();
        MenuItem::new(label)
            .key(s.id(&key))
            .checked(checked)
            .on_select(move |st: &mut State| pick(st, &to, &f))
    };
    match &s.op.input {
        Some(Input::Bytes { max, .. }) => {
            for (i, name) in offered(*max) {
                let f = Box::new(move |s: &mut Setting| s.unit = i);
                menu = menu.item(item(name, format!("setting-unit-{name}"), i == s.unit, f));
            }
        }
        Some(Input::Models { choices, .. }) => {
            for c in choices.iter().filter(|c| addable(s, &c.name)) {
                let name = c.name.clone();
                let f = Box::new(move |s: &mut Setting| s.list.push(name.clone()));
                menu = menu.item(item(
                    &c.display,
                    format!("setting-add-{}", c.name),
                    false,
                    f,
                ));
            }
        }
        Some(Input::Model { choices }) => {
            // What the menu shows is checked only once it holds a pick or a value it can show.
            let shown = s.picked || s.kept.is_none();
            let f = Box::new(|s: &mut Setting| {
                s.one = None;
                s.picked = true;
            });
            menu = menu.item(item(
                "None",
                "setting-choice-none".into(),
                shown && s.one.is_none(),
                f,
            ));
            for c in choices {
                let name = c.name.clone();
                let f = Box::new(move |s: &mut Setting| {
                    s.one = Some(name.clone());
                    s.picked = true;
                });
                let on = shown && s.one.as_ref() == Some(&c.name);
                menu = menu.item(item(
                    &c.display,
                    format!("setting-choice-{}", c.name),
                    on,
                    f,
                ));
            }
        }
        Some(Input::Role { choices, many }) => {
            for name in choices {
                let on = s.list.contains(name);
                menu = match many {
                    true => {
                        let held = name.clone();
                        menu.item(
                            MenuItem::new(name.as_str())
                                .key(format!("setting-choice-{name}"))
                                .checked(on)
                                .on_select(move |st: &mut State| toggle_role(st, &held)),
                        )
                    }
                    false => {
                        let held = name.clone();
                        let f = Box::new(move |s: &mut Setting| s.list = vec![held.clone()]);
                        let shown = names.get(name).unwrap_or(name);
                        menu.item(item(shown, format!("setting-choice-{name}"), on, f))
                    }
                };
            }
        }
        _ => return,
    }
    menu.build_overlay(k, layer);
}

/// The bound's words and the console's refusal, the "why", and the buttons under them.
pub(super) fn draft(s: &Setting, k: &Kit) -> Vec<El> {
    let mut out = Vec::new();
    if let Some(bound) = &s.op.bound {
        out.push(
            text(bound.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key(s.id("setting-bound")),
        );
    }
    if let Some(r) = &s.refused {
        out.push(
            text(r.clone())
                .font(k.ty.ui)
                .color(k.c.danger.fg)
                .wrap()
                .key(s.id("setting-refused")),
        );
    }
    let to = s.target();
    let mut why = TextInput::new(&s.why)
        .selection_color(crate::ui::theme::selection(k))
        .label("Why")
        .placeholder("Why are you changing it?")
        .width(None)
        .read_only(s.busy)
        // Rune may ask after the screen has gone (t-1177): the event is dropped.
        .on_edit_opt(move |st: &mut State| held_by(st, &to).map(|s| &mut s.why));
    if let Some(key) = s.target() {
        why = why.on_change(move |st: &mut State, _| {
            if let Screen::Section(s) = st.top_mut() {
                s.typed(&key);
            }
        });
    }
    out.push(why.build(k).key(s.id("setting-why")));
    let button = |words: &str, key: &str, clear: bool| {
        let to = s.target();
        let mut button = Button::new(words);
        if key == "setting-set" {
            button = button.variant(ButtonVariant::Contrast);
        }
        button
            .disabled(s.busy)
            .on_press(move |st: &mut State| write(st, &to, clear))
            .build(k)
            .key(s.id(key))
    };
    let mut buttons = row().w_full().flex_wrap().gap(8.0);
    if s.op.input.is_some() {
        buttons = buttons.child(button("Set", "setting-set", false));
    }
    if s.row {
        buttons = buttons.child(
            Button::new("Cancel")
                .disabled(s.busy)
                .on_press(|st: &mut State| {
                    if let Screen::Section(s) = st.top_mut() {
                        s.cancel();
                    }
                })
                .build(k)
                .key(s.id("setting-cancel")),
        );
    }
    if s.op.is_set() {
        buttons = buttons.child(button("Use the default", "setting-clear", true));
    }
    out.push(buttons);
    out
}

pub(crate) fn view(s: &Setting, k: &Kit, back: bool, device: &Device) -> El {
    let mut body = col()
        .w_full()
        .px(16.0)
        .pt(8.0)
        .gap(8.0)
        .child(control(s, &BTreeMap::new(), k));
    for part in draft(s, k) {
        body = body.child(part);
    }
    let models = matches!(s.op.input, Some(Input::Models { .. } | Input::Model { .. }));
    if !models || s.op.value != s.op.default || s.op.is_set() {
        let default = if models || s.op.default.is_array() {
            super::section::display(&s.op.default, s.op.input.as_ref(), &BTreeMap::new())
        } else {
            client::typed(&s.op.default)
        };
        body = body.child(
            text(format!("Default {default}"))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    }
    let mut out = col()
        .key("setting")
        .w_full()
        .h_full()
        .child(settings::head(&s.op.key, back, k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(super::settings::column(body.pb(16.0), k, device)),
        );
    if let Some(l) = &s.line {
        out = out.child(super::settings::column(
            note(l.clone(), k).w_full().key("setting-line"),
            k,
            device,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, KeyEvent, Mods};
    use serde_json::json;

    use super::super::settings::tests::{fill, reach, sent, settings, settled};
    use super::*;
    use crate::fixtures::Fake;
    use crate::ui_tests::{KEPT, click, compare, has, press, read, texts};

    /// Opens the section `row` of Settings, then the setting `key`.
    fn open(fake: &Arc<Fake>, row: &str, key: &str) -> rune::Runtime<State> {
        let mut rt = settings(fake);
        click(&mut rt, row);
        reach(&mut rt, &format!("setting-{key}"));
        click(&mut rt, &format!("setting-{key}"));
        assert!(has(&rt, "setting"), "{key} opened");
        rt
    }

    /// Opens the section `row` of Settings and brings the row of `key` into view.
    fn on_row(fake: &Arc<Fake>, row: &str, key: &str) -> rune::Runtime<State> {
        let mut rt = settings(fake);
        click(&mut rt, row);
        reach(&mut rt, &format!("setting-{key}"));
        rt
    }

    /// Sets what the row of `key` holds with a why, and gives the value sent.
    fn set_row(rt: &mut rune::Runtime<State>, fake: &Fake, key: &str) -> serde_json::Value {
        reach(rt, &format!("setting-why-{key}"));
        fill(rt, &format!("setting-why-{key}"), "test");
        reach(rt, &format!("setting-set-{key}"));
        click(rt, &format!("setting-set-{key}"));
        settled(rt);
        let (url, body) = sent(fake).pop().expect("a write was sent");
        assert_eq!(url, format!("{KEPT}/api/settings"));
        assert_eq!((&body["key"], &body["why"]), (&json!(key), &json!("test")));
        assert!(!has(rt, "setting"), "no screen opens");
        body["value"].clone()
    }

    fn row_value(rt: &mut rune::Runtime<State>, key: &str) -> String {
        read(rt, |st| match st.top() {
            Screen::Section(s) => s
                .held(key)
                .map(|s| s.value.text.clone())
                .unwrap_or_default(),
            _ => String::new(),
        })
    }

    /// Sets what the control holds with a why, and gives the value sent.
    fn set(rt: &mut rune::Runtime<State>, fake: &Fake) -> serde_json::Value {
        fill(rt, "setting-why", "test");
        click(rt, "setting-set");
        settled(rt);
        let (url, body) = sent(fake).pop().expect("a write was sent");
        assert_eq!(url, format!("{KEPT}/api/settings"));
        body["value"].clone()
    }

    #[test]
    fn the_thread_menu_and_the_steppers_are_44_point_glyphs() {
        let want = [
            (
                "setting-less-jobs.job_timeout_secs",
                "Less of jobs.job_timeout_secs",
            ),
            (
                "setting-more-jobs.job_timeout_secs",
                "More of jobs.job_timeout_secs",
            ),
            ("thread-more", "Thread actions"),
        ];
        let fake = Arc::new(Fake::console());
        let setting = on_row(&fake, "settings-limits", "jobs.job_timeout_secs");
        let fake = Arc::new(Fake::console());
        let thread = crate::ui::thread::tests::opened(&fake, crate::ui_tests::PHONE, 10);
        let screens = [&setting, &setting, &thread];
        let sizes: Vec<_> = want
            .iter()
            .zip(screens)
            .map(|((key, _), rt)| {
                let e = crate::ui_tests::on_screen(rt)
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some(*key))
                    .unwrap_or_else(|| panic!("no {key}"));
                (*key, e.rect[2], e.rect[3])
            })
            .collect();
        assert!(
            sizes.iter().all(|(_, w, h)| *w >= 44.0 && *h >= 44.0),
            "under 44: {sizes:?}"
        );
        for ((key, name), rt) in want.iter().zip(screens) {
            crate::ui::icons::assert_glyph(rt, key, name);
        }
    }

    #[test]
    fn a_number_steps_on_its_row_and_is_sent_only_on_set() {
        let fake = Arc::new(Fake::console());
        let mut rt = on_row(&fake, "settings-limits", "jobs.job_timeout_secs");
        assert!(
            texts(&rt).contains(&"seconds".to_owned()),
            "the unit beside the number"
        );
        assert!(
            !has(&rt, "setting-set-jobs.job_timeout_secs"),
            "a row not changed is closed"
        );
        click(&mut rt, "setting-more-jobs.job_timeout_secs");
        assert_eq!(
            row_value(&mut rt, "jobs.job_timeout_secs"),
            "7260",
            "a minute a step"
        );
        assert!(
            has(&rt, "setting-set-jobs.job_timeout_secs")
                && has(&rt, "setting-cancel-jobs.job_timeout_secs")
                && has(&rt, "setting-bound-jobs.job_timeout_secs")
        );
        click(&mut rt, "setting-less-jobs.job_timeout_secs");
        click(&mut rt, "setting-less-jobs.job_timeout_secs");
        assert_eq!(row_value(&mut rt, "jobs.job_timeout_secs"), "7140");
        fill(&mut rt, "setting-value-jobs.job_timeout_secs", "4");
        assert!(sent(&fake).is_empty(), "nothing before Set");
        assert_eq!(
            set_row(&mut rt, &fake, "jobs.job_timeout_secs"),
            json!(60),
            "below the bound goes as the bound"
        );
        assert!(
            !has(&rt, "setting-set-jobs.job_timeout_secs"),
            "the row closes once it is done"
        );
        assert!(has(&rt, "setting-line-jobs.job_timeout_secs"));
    }

    #[test]
    fn bytes_take_their_unit_from_a_menu_on_the_row() {
        let fake = Arc::new(Fake::console());
        let mut rt = on_row(&fake, "settings-limits", "console.file_max_bytes");
        assert_eq!(row_value(&mut rt, "console.file_max_bytes"), "9.54");
        // The value read, shown rounded, goes back as it was read.
        click(&mut rt, "setting-console.file_max_bytes");
        assert_eq!(
            set_row(&mut rt, &fake, "console.file_max_bytes"),
            json!(10_000_000)
        );
        click(&mut rt, "setting-unit-console.file_max_bytes");
        assert!(
            has(&rt, "setting-unit-KB-console.file_max_bytes")
                && has(&rt, "setting-unit-MB-console.file_max_bytes")
        );
        assert!(
            !has(&rt, "setting-unit-GB-console.file_max_bytes"),
            "a unit past the bound is not offered"
        );
        click(&mut rt, "setting-unit-KB-console.file_max_bytes");
        fill(&mut rt, "setting-value-console.file_max_bytes", "2");
        reach(&mut rt, "setting-set-console.file_max_bytes");
        compare(&mut rt, "setting-bytes-phone");
        assert_eq!(sent(&fake).len(), 1, "nothing more before Set");
        assert_eq!(
            set_row(&mut rt, &fake, "console.file_max_bytes"),
            json!(2048)
        );
    }

    #[test]
    fn cancel_puts_the_value_back_and_closes_the_row() {
        let fake = Arc::new(Fake::console());
        let mut rt = on_row(&fake, "settings-limits", "jobs.job_timeout_secs");
        click(&mut rt, "setting-more-jobs.job_timeout_secs");
        reach(&mut rt, "setting-cancel-jobs.job_timeout_secs");
        click(&mut rt, "setting-cancel-jobs.job_timeout_secs");
        assert_eq!(row_value(&mut rt, "jobs.job_timeout_secs"), "7200");
        assert!(!has(&rt, "setting-set-jobs.job_timeout_secs"));
        assert!(sent(&fake).is_empty());
    }

    #[test]
    fn a_second_row_is_left_as_it_is_while_one_is_unsent() {
        let fake = Arc::new(Fake::console());
        let mut rt = on_row(&fake, "settings-limits", "jobs.job_timeout_secs");
        // Pressing a name opens its row with no change, which holds nothing back.
        click(&mut rt, "setting-jobs.job_timeout_secs");
        assert!(has(&rt, "setting-set-jobs.job_timeout_secs"));
        reach(&mut rt, "setting-limits.git_timeout_secs");
        click(&mut rt, "setting-more-limits.git_timeout_secs");
        assert!(
            has(&rt, "setting-set-limits.git_timeout_secs")
                && !has(&rt, "setting-set-jobs.job_timeout_secs")
        );
        let typed = row_value(&mut rt, "limits.git_timeout_secs");
        for other in ["jobs.job_timeout_secs", "service.lane_wait_move_secs"] {
            let before = row_value(&mut rt, other);
            reach(&mut rt, &format!("setting-{other}"));
            click(&mut rt, &format!("setting-more-{other}"));
            assert_eq!(row_value(&mut rt, other), before);
            fill(&mut rt, &format!("setting-value-{other}"), "5");
            assert_eq!(row_value(&mut rt, other), before, "typing is put back");
            let words = texts(&rt);
            let above = words.contains(&"Set or cancel the change above first".to_owned());
            let below = words.contains(&"Set or cancel the change below first".to_owned());
            assert!(above != below, "{other}: {words:?}");
            assert!(has(&rt, &format!("setting-blocked-{other}")));
        }
        assert_eq!(row_value(&mut rt, "limits.git_timeout_secs"), typed);
        // Nor does a row with a menu open it.
        reach(&mut rt, "setting-choice-console.yardd_replies_to");
        click(&mut rt, "setting-choice-console.yardd_replies_to");
        assert!(!has(
            &rt,
            "setting-choice-flywheel-console.yardd_replies_to"
        ));
        assert!(has(&rt, "setting-blocked-console.yardd_replies_to"));
        assert!(sent(&fake).is_empty());
    }

    #[test]
    fn a_refusal_shows_on_the_row_and_keeps_what_was_typed() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(
            400,
            r#"{"ok":false,"error":"refused","detail":"jobs.job_timeout_secs must be 60 to 86400"}"#,
        );
        let mut rt = on_row(&fake, "settings-limits", "jobs.job_timeout_secs");
        fill(&mut rt, "setting-value-jobs.job_timeout_secs", "99");
        reach(&mut rt, "setting-set-jobs.job_timeout_secs");
        click(&mut rt, "setting-set-jobs.job_timeout_secs");
        assert!(texts(&rt).contains(&"Say why you are changing it".to_owned()));
        assert!(sent(&fake).is_empty(), "nothing is sent without a why");
        fill(&mut rt, "setting-why-jobs.job_timeout_secs", "test");
        reach(&mut rt, "setting-set-jobs.job_timeout_secs");
        click(&mut rt, "setting-set-jobs.job_timeout_secs");
        settled(&mut rt);
        assert!(texts(&rt).contains(&"jobs.job_timeout_secs must be 60 to 86400".to_owned()));
        assert_eq!(row_value(&mut rt, "jobs.job_timeout_secs"), "99");
        compare(&mut rt, "setting-refused-phone");
    }

    #[test]
    fn a_roles_model_of_none_sends_an_empty_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = on_row(&fake, "settings-models", "roles.surveyor.model");
        assert!(texts(&rt).contains(&"Claude Opus 5.5".to_owned()));
        click(&mut rt, "setting-choice-roles.surveyor.model");
        click(&mut rt, "setting-choice-none-roles.surveyor.model");
        assert!(
            !has(&rt, "setting-choice-none-roles.surveyor.model"),
            "the menu closes on a pick"
        );
        assert!(sent(&fake).is_empty(), "nothing before Set");
        assert_eq!(set_row(&mut rt, &fake, "roles.surveyor.model"), json!([]));
        click(&mut rt, "setting-choice-roles.surveyor.model");
        click(&mut rt, "setting-choice-gemini-4-pro-roles.surveyor.model");
        assert_eq!(
            set_row(&mut rt, &fake, "roles.surveyor.model"),
            json!(["gemini-4-pro"])
        );
    }

    #[test]
    fn model_setting_default_uses_display_names() {
        let fake = Arc::new(Fake::console());
        let rt = open(&fake, "settings-models", "models.fix");
        let shown = texts(&rt);
        assert!(
            shown.contains(&"Default Claude Sonnet 5.5".to_owned()),
            "expected a display name for the default, got {shown:?}"
        );
    }

    #[test]
    fn model_setting_default_visibility_and_order() {
        let fake = Arc::new(Fake::console());
        let rt = open(&fake, "settings-models", "models.review.small");
        assert!(
            !texts(&rt).iter().any(|t| t.starts_with("Default ")),
            "an unchanged and unset model has no default line"
        );

        let mut data: Value = serde_json::from_str(crate::fixtures::settings::SETTINGS).unwrap();
        let op = data["operating"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|o| o["key"] == "models.fix")
            .unwrap();
        op["default"] = json!(["claude-sonnet-5-5", "gemini-4-pro", "unknown"]);
        let fake = Arc::new(Fake::console());
        fake.serve("/api/settings", data.to_string());
        let rt = open(&fake, "settings-models", "models.fix");
        assert!(
            texts(&rt)
                .contains(&"Default Claude Sonnet 5.5, then Gemini 4 Pro, then unknown".to_owned())
        );
    }

    #[test]
    fn models_are_removed_and_added_at_the_foot() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        let shown = texts(&rt);
        assert!(
            shown.contains(&"GPT-6.1 Terra".to_owned())
                && shown.contains(&"Claude Sonnet 5.5".to_owned())
        );
        assert!(
            has(&rt, "setting-bound"),
            "the bound's words stay under the list"
        );
        compare(&mut rt, "setting-models-phone");
        click(&mut rt, "setting-remove-fiber/codex/gpt-6.1-terra");
        click(&mut rt, "setting-add");
        assert!(
            !has(&rt, "setting-add-claude-sonnet-5-5"),
            "a model already listed is not offered"
        );
        click(&mut rt, "setting-add-claude-opus-5-5");
        assert_eq!(
            set(&mut rt, &fake),
            json!(["claude-sonnet-5-5", "claude-opus-5-5"])
        );
    }

    #[test]
    fn model_handle_has_a_44_point_target() {
        let fake = Arc::new(Fake::console());
        let rt = open(&fake, "settings-models", "models.fix");
        let e = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("setting-models-handle-fiber/codex/gpt-6.1-terra"))
            .expect("model handle");
        assert!(
            e.rect[2] >= 44.0 && e.rect[3] >= 44.0,
            "handle rect: {:?}",
            e.rect
        );
    }

    #[test]
    fn model_handle_has_a_44_point_target_on_ipad_and_mac() {
        for size in [(834.0, 1194.0), crate::ui_tests::MAC] {
            let fake = Arc::new(Fake::console());
            let mut rt = crate::ui_tests::runtime(&fake, crate::ui_tests::kept(KEPT), size);
            rt.update(|st, _| super::super::home::refresh(st));
            crate::ui_tests::until(&mut rt, crate::ui_tests::home_settled);
            rt.update(|st, _| super::super::settings::open(st));
            crate::ui_tests::until(
                &mut rt,
                |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()),
            );
            click(&mut rt, "settings-models");
            reach(&mut rt, "setting-models.fix");
            click(&mut rt, "setting-models.fix");
            let e =
                crate::ui_tests::element(&rt, "setting-models-handle-fiber/codex/gpt-6.1-terra")
                    .expect("model handle");
            assert!(
                e.rect[2] >= 44.0 && e.rect[3] >= 44.0,
                "{size:?}: {:?}",
                e.rect
            );
        }
    }

    #[test]
    fn model_handle_does_not_cover_its_words_or_remove_button() {
        let fake = Arc::new(Fake::console());
        let rt = open(&fake, "settings-models", "models.fix");
        let all = crate::ui_tests::on_screen(&rt);
        let handle = all
            .iter()
            .find(|e| e.key.as_deref() == Some("setting-models-handle-fiber/codex/gpt-6.1-terra"))
            .unwrap();
        let remove = all
            .iter()
            .find(|e| e.key.as_deref() == Some("setting-remove-fiber/codex/gpt-6.1-terra"))
            .unwrap();
        let words = all
            .iter()
            .find(|e| e.text.as_deref() == Some("GPT-6.1 Terra"))
            .unwrap();
        assert!(
            handle.rect[0] + handle.rect[2] <= words.rect[0],
            "handle {:?}, words {:?}",
            handle.rect,
            words.rect
        );
        assert!(
            handle.rect[0] + handle.rect[2] <= remove.rect[0],
            "handle {:?}, remove {:?}",
            handle.rect,
            remove.rect
        );
    }

    #[test]
    fn dragging_the_handle_reorders_the_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        let first =
            crate::ui_tests::element(&rt, "setting-models-handle-fiber/codex/gpt-6.1-terra")
                .unwrap()
                .rect;
        let second = crate::ui_tests::element(&rt, "setting-models-handle-claude-sonnet-5-5")
            .unwrap()
            .rect;
        let x = first[0] + first[2] / 2.0;
        let y = first[1] + first[3] / 2.0;
        let end = second[1] + second[3] / 2.0;
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        for step in 1..=10 {
            rt.pointer_move(x, y + (end - y) * step as f32 / 10.0);
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(x, end);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            set(&mut rt, &fake),
            json!(["claude-sonnet-5-5", "fiber/codex/gpt-6.1-terra"])
        );
    }

    #[test]
    fn the_handle_reorders_the_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        click(&mut rt, "setting-models-handle-fiber/codex/gpt-6.1-terra");
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods {
                alt: true,
                ..Mods::default()
            },
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(
            set(&mut rt, &fake),
            json!(["claude-sonnet-5-5", "fiber/codex/gpt-6.1-terra"])
        );
    }

    #[test]
    fn the_last_model_cannot_be_removed() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        click(&mut rt, "setting-remove-claude-sonnet-5-5");
        click(&mut rt, "setting-remove-fiber/codex/gpt-6.1-terra");
        assert_eq!(set(&mut rt, &fake), json!(["fiber/codex/gpt-6.1-terra"]));
    }

    #[test]
    fn a_role_is_picked_from_the_configured_roles() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-limits", "alerts.host");
        click(&mut rt, "setting-choice");
        for role in ["surveyor", "flywheel", "switchyard", "design"] {
            assert!(
                has(&rt, &format!("setting-choice-{role}")),
                "{role} offered"
            );
        }
        // The setting holds "switchyard": a pick adds a copy, in the order picked.
        click(&mut rt, "setting-choice-flywheel");
        assert!(
            has(&rt, "setting-choice-design"),
            "the menu stays open for the next pick"
        );
        press(&mut rt, Key::Escape);
        assert_eq!(set(&mut rt, &fake), json!(["switchyard", "flywheel"]));
        // Taking the first one off leaves the second, which goes as its name.
        let mut rt = open(&fake, "settings-limits", "alerts.host");
        click(&mut rt, "setting-choice");
        click(&mut rt, "setting-choice-flywheel");
        click(&mut rt, "setting-choice-switchyard");
        press(&mut rt, Key::Escape);
        assert_eq!(
            set(&mut rt, &fake),
            json!("flywheel"),
            "one role goes as its name"
        );
        // The last one cannot be taken off.
        let mut rt = open(&fake, "settings-limits", "alerts.host");
        click(&mut rt, "setting-choice");
        click(&mut rt, "setting-choice-switchyard");
        press(&mut rt, Key::Escape);
        assert_eq!(
            set(&mut rt, &fake),
            json!("switchyard"),
            "the last one stays on"
        );
    }

    #[test]
    fn one_role_replaces_the_one_held() {
        let fake = Arc::new(Fake::console());
        let mut rt = on_row(&fake, "settings-limits", "console.yardd_replies_to");
        click(&mut rt, "setting-choice-console.yardd_replies_to");
        click(&mut rt, "setting-choice-flywheel-console.yardd_replies_to");
        assert!(
            !has(&rt, "setting-choice-design-console.yardd_replies_to"),
            "the menu closes on a pick"
        );
        assert!(sent(&fake).is_empty(), "nothing before Set");
        assert_eq!(
            set_row(&mut rt, &fake, "console.yardd_replies_to"),
            json!("flywheel")
        );
    }

    /// A setting as the console reads it, with `value` and `input`.
    fn made(value: serde_json::Value, bound: &str, input: serde_json::Value) -> Setting {
        let op =
            json!({"key": "k", "value": value, "default": value, "bound": bound, "input": input});
        Setting::new(&serde_json::from_value(op).expect("a setting"))
    }

    fn pool() -> serde_json::Value {
        json!([
            {"name": "a", "display": "A", "family": "one"},
            {"name": "b", "display": "B", "family": "two"},
            {"name": "c", "display": "C", "family": "three"}
        ])
    }

    #[test]
    fn a_list_of_roles_is_kept_until_it_is_changed() {
        let roles = json!({"kind": "role", "choices": ["surveyor", "flywheel", "switchyard"], "many": true});
        let s = made(json!(["switchyard", "flywheel"]), "roles", roles.clone());
        assert_eq!(s.held(), Ok(json!(["switchyard", "flywheel"])));
        let s = made(json!("switchyard"), "roles", roles);
        assert_eq!(s.held(), Ok(json!("switchyard")));
    }

    #[test]
    fn a_roles_model_the_menu_cannot_show_is_kept_until_one_is_picked() {
        let input = json!({"kind": "model", "choices": pool()});
        // Several models as a fallback list go back as they were.
        let mut s = made(json!(["a", "b"]), "models", input.clone());
        assert_eq!(s.held(), Ok(json!(["a", "b"])));
        s.picked = true;
        s.one = Some("c".into());
        assert_eq!(s.held(), Ok(json!(["c"])), "a pick replaces them");
        // Tiers are a string in the read, and have no value to send back.
        let tiers = r#"small = ["a"], normal = ["b"], deep = ["c"]"#;
        let mut s = made(json!(tiers), "models", input.clone());
        assert!(
            s.held().is_err(),
            "nothing is sent for the tiers unless the owner replaces them"
        );
        s.picked = true;
        s.one = None;
        assert_eq!(s.held(), Ok(json!([])), "None replaces them");
        // One model, and none, are what the menu shows.
        assert_eq!(
            made(json!(["b"]), "models", input.clone()).held(),
            Ok(json!(["b"]))
        );
        assert_eq!(made(json!([]), "models", input).held(), Ok(json!([])));
    }

    #[test]
    fn a_byte_value_out_of_bound_goes_as_the_bound() {
        let input = json!({"kind": "bytes", "min": 1024, "max": 1_048_576});
        // A file may hold one: config load takes file_max_bytes = 5.
        let s = made(json!(5), "1024 to 1048576", input.clone());
        assert_eq!(s.held(), Ok(json!(1024)));
        let s = made(json!(2_000_000), "1024 to 1048576", input.clone());
        assert_eq!(s.held(), Ok(json!(1_048_576)));
        assert_eq!(
            made(json!(4096), "1024 to 1048576", input).held(),
            Ok(json!(4096))
        );
    }

    #[test]
    fn off_is_held_and_stepped_to() {
        let fake = Arc::new(Fake::console());
        let mut rt = on_row(&fake, "settings-limits", "service.lane_wait_move_secs");
        fill(&mut rt, "setting-value-service.lane_wait_move_secs", "300");
        click(&mut rt, "setting-less-service.lane_wait_move_secs");
        assert_eq!(
            row_value(&mut rt, "service.lane_wait_move_secs"),
            "0",
            "down from the least is off"
        );
        click(&mut rt, "setting-more-service.lane_wait_move_secs");
        assert_eq!(
            row_value(&mut rt, "service.lane_wait_move_secs"),
            "300",
            "up from off is the least"
        );
        fill(&mut rt, "setting-value-service.lane_wait_move_secs", "100");
        assert_eq!(
            set_row(&mut rt, &fake, "service.lane_wait_move_secs"),
            json!(300),
            "between off and the least goes as the least"
        );
        click(&mut rt, "setting-service.lane_wait_move_secs");
        fill(&mut rt, "setting-value-service.lane_wait_move_secs", "0");
        assert_eq!(
            set_row(&mut rt, &fake, "service.lane_wait_move_secs"),
            json!(0)
        );
        // A setting with no off stays at its least.
        let mut rt = on_row(&fake, "settings-limits", "limits.git_timeout_secs");
        fill(&mut rt, "setting-value-limits.git_timeout_secs", "0");
        assert_eq!(
            set_row(&mut rt, &fake, "limits.git_timeout_secs"),
            json!(30)
        );
    }

    /// Reads the list of models back from the control.
    fn listed(rt: &mut rune::Runtime<State>) -> Vec<String> {
        read(rt, |st| match st.top() {
            Screen::Setting(s) => s.list.clone(),
            _ => Vec::new(),
        })
    }

    #[test]
    fn a_list_editor_shows_the_value_read_after_use_the_default() {
        use super::super::settings::tests::with;
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/settings",
            with("models.fix", json!(["claude-sonnet-5-5"]), json!("owner")),
        );
        let mut rt = open(&fake, "settings-models", "models.fix");
        assert_eq!(listed(&mut rt), ["claude-sonnet-5-5"]);
        let default = with(
            "models.fix",
            json!(["fiber/codex/gpt-6.1-terra"]),
            json!(null),
        );
        fake.after_write("POST /api/settings", "/api/settings", default);
        fill(&mut rt, "setting-why", "back to normal");
        reach(&mut rt, "setting-clear");
        click(&mut rt, "setting-clear");
        settled(&mut rt);
        assert_eq!(listed(&mut rt), ["fiber/codex/gpt-6.1-terra"]);
    }

    #[test]
    fn an_author_list_keeps_a_family_each_review_list_lacks() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        click(&mut rt, "setting-add");
        // The reviews' google models are the ones that must stay outside the authors.
        assert!(
            !has(&rt, "setting-add-gemini-4-pro"),
            "it would leave the small review no family outside"
        );
        assert!(has(&rt, "setting-add-claude-opus-5-5"));
        click(&mut rt, "setting-add-claude-opus-5-5");
        click(&mut rt, "setting-remove-fiber/codex/gpt-6.1-terra");
        assert_eq!(listed(&mut rt), ["claude-sonnet-5-5", "claude-opus-5-5"]);
        // The same list, forced past the control, is refused in words, not sent.
        let sent_before = sent(&fake).len();
        rt.update(|st, _| {
            if let Screen::Setting(s) = st.top_mut() {
                s.list.push("gemini-4-pro".into());
            }
        });
        fill(&mut rt, "setting-why", "test");
        click(&mut rt, "setting-set");
        settled(&mut rt);
        assert!(has(&rt, "setting-refused"));
        assert_eq!(sent(&fake).len(), sent_before, "nothing was sent");
    }

    #[test]
    fn a_review_list_keeps_a_family_no_author_list_has() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.review.small");
        // gemini is the only family outside the authors': an author's model may join it, not replace it.
        click(&mut rt, "setting-add");
        click(&mut rt, "setting-add-claude-opus-5-5");
        click(&mut rt, "setting-remove-gemini-4-pro");
        assert_eq!(
            listed(&mut rt),
            ["gemini-4-pro", "claude-opus-5-5"],
            "its removal is not offered"
        );
        click(&mut rt, "setting-remove-claude-opus-5-5");
        assert_eq!(set(&mut rt, &fake), json!(["gemini-4-pro"]));
    }

    #[test]
    fn the_family_rule_is_applied_to_a_list_as_held() {
        let input = json!({"kind": "models", "choices": pool(),
            "family": {"as": "reviewer", "authors": ["one"]}});
        let mut s = made(json!(["b"]), "models", input);
        assert_eq!(s.held(), Ok(json!(["b"])));
        s.list = vec!["a".into()];
        assert!(s.held().is_err());
        s.list = vec!["a".into(), "c".into()];
        assert!(s.held().is_ok());
    }

    #[test]
    fn file_kinds_are_switches_and_the_last_one_stays_on() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-limits", "console.file_kinds");
        compare(&mut rt, "setting-kinds-phone");
        let kinds = [
            "png", "jpeg", "webp", "gif", "pdf", "html", "svg", "markdown", "csv", "json", "text",
        ];
        for kind in kinds {
            click(&mut rt, &format!("setting-kind-{kind}"));
        }
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Setting(s) if s.list == ["text"])
        ));
        click(&mut rt, "setting-kind-pdf");
        assert_eq!(
            set(&mut rt, &fake),
            json!(["pdf", "text"]),
            "in the order of the choices"
        );
    }

    #[test]
    fn a_tiered_step_shows_its_tiers_under_its_name() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-models");
        assert!(has(&rt, "Review"));
        assert!(
            !has(&rt, "setting-models.review"),
            "the step has no row of its own"
        );
        for tier in ["small", "normal", "deep"] {
            assert!(has(&rt, &format!("setting-models.review.{tier}")));
        }
        assert!(
            has(&rt, "setting-models.fix"),
            "an untiered step is one row"
        );
    }
}
