//! One operating setting (D-326-1), edited with the control its `input` names (console-api.md,
//! Settings, "How a value is edited"): a whole number with its unit and a stepper, bytes with a
//! unit menu, an ordered list of models, a menu of models or roles, or a switch per file kind.
//! Each holds the value within its bound, so the bound is never refused from here; the bound's
//! words stay under the control. A required "why", Set, and "Use the default" when it is set. The
//! console's refusal shows under the control in its own words.

use rune::{El, InputMode, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Kit, Menu, MenuItem, SortableItem, SortableList, SortableMove, SortableState, Switch,
    TextInput,
};
use serde_json::{Value, json};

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
}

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
        };
        s.show(&op.value.clone());
        s
    }

    /// Puts `value` in the control.
    fn show(&mut self, value: &Value) {
        let names = |v: &Value| match v {
            Value::Array(v) => v.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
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
                self.one = names(value).into_iter().next().filter(|_| self.kept.is_none());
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
                let n: i64 = self.value.text.trim().parse().map_err(|_| "Type a whole number".to_owned())?;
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
                let x: f64 = typed.parse().ok().filter(|x: &f64| x.is_finite() && *x >= 0.0).ok_or("Type a number")?;
                let n = (x * UNITS[self.unit].1 as f64).round() as u64;
                Ok(json!(n.clamp(*min, *max)))
            }
            Some(Input::Models { .. }) if !self.family_holds(&self.list) => {
                Err("Keep a model whose family no author model shares, in every review list".to_owned())
            }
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
        let Some(Input::Models { choices, family: Some(rule) }) = &self.op.input else {
            return true;
        };
        let families: Vec<String> = list
            .iter()
            .map(|name| choices.iter().find(|c| c.name == *name).and_then(|c| c.family.clone()).unwrap_or_else(|| name.clone()))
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
        let reload = self.reload.take().filter(|sent| self.held().as_ref() == Ok(sent));
        self.op = op.clone();
        if reload.is_some() {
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
    let unit = offered(max).map(|(i, _)| i).filter(|i| n >= UNITS[*i].1).last().unwrap_or(0);
    let typed = format!("{:.2}", n as f64 / UNITS[unit].1 as f64);
    let typed = typed.trim_end_matches('0').trim_end_matches('.').to_owned();
    (typed, unit)
}

fn find(st: &mut State) -> Option<&mut Setting> {
    match st.top_mut() {
        Screen::Setting(s) => Some(s),
        _ => None,
    }
}

/// Sends the value the control holds, or with `clear` the file's value, with the why typed.
fn write(st: &mut State, clear: bool) {
    let Some(s) = find(st) else {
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
    let Screen::Setting(s) = screen else {
        return;
    };
    s.busy = false;
    match answer {
        Err(WriteError::Refused(words)) => {
            s.refused = Some(words);
            s.line = None;
        }
        answer => {
            if answer.is_ok() {
                s.reload = s.sent.take();
                s.why = TextEdit::default();
            }
            s.line = Some(settings::said(answer, "Done"));
        }
    }
}

/// The stepper: `by` steps from the number typed, or from the value read when none is.
fn step(st: &mut State, by: i64) {
    let Some(s) = find(st) else {
        return;
    };
    let Some(Input::Int { min, max, unit, off }) = &s.op.input else {
        return;
    };
    let size = if unit == "seconds" { 60 } else { 1 };
    let from = s.value.text.trim().parse().ok().or(s.op.value.as_i64()).unwrap_or(*min);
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
    choices.iter().find(|c| c.name == name).map_or(name, |c| c.display.as_str())
}

fn menu_trigger(label: String, key: &str, disabled: bool, k: &Kit) -> El {
    let button = Button::new(label)
        .disabled(disabled)
        .on_press(|st: &mut State| {
            if let Some(s) = find(st) {
                s.menu = !s.menu;
            }
        })
        .build(k)
        .key(key);
    Menu::new("setting-menu").trigger(button).open(false).build_trigger(k)
}

/// The control the setting's `input` names.
fn control(s: &Setting, k: &Kit) -> El {
    let number = |mode: InputMode| {
        TextInput::new(&s.value).selection_color(crate::ui::theme::selection(k))
            .label("Value")
            .width(None)
            .invalid(s.refused.is_some())
            .read_only(s.busy)
            .input_mode(mode)
            .on_edit_opt(|st: &mut State| match st.top_mut() {
                Screen::Setting(s) => Some(&mut s.value),
                // Rune may ask after the screen has gone (t-1177): the event is dropped.
                _ => None,
            })
            .build(k)
            .key("setting-value")
            .grow(1.0)
    };
    let held = |e: El| row().w_full().flex_wrap().gap(8.0).center_y().child(e);
    match &s.op.input {
        Some(Input::Int { unit, .. }) => {
            let mut out = held(number(InputMode::Numeric));
            if unit != "count" {
                let unit = if unit == "percent" { "%" } else { unit.as_str() };
                out = out.child(text(unit).font(k.ty.ui).color(k.c.text_muted).key("setting-unit"));
            }
            let stepper = |svg, name: &str, key: &str, by: i64| {
                icons::glyph(svg, name)
                    .disabled(s.busy)
                    .on_press(move |st: &mut State| step(st, by))
                    .build(k)
                    .key(key)
            };
            out.child(stepper(&icons::MINUS, "Less", "setting-less", -1))
                .child(stepper(&icons::PLUS, "More", "setting-more", 1))
        }
        Some(Input::Bytes { .. }) => held(number(InputMode::Decimal))
            .child(menu_trigger(UNITS[s.unit].0.to_owned(), "setting-unit", s.busy, k)),
        Some(Input::Models { choices, .. }) => {
            let last = s.list.len() == 1;
            let items = s.list.iter().map(|name| {
                let shown = display(choices, name).to_owned();
                // A model whose removal would leave the family rule unmet stays.
                let kept = s.list.iter().filter(|n| *n != name).cloned().collect::<Vec<_>>();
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
                    .child(super::icons::mark(&super::icons::GRIP, k.ty.ui.size, k.c.text_muted));
                let words = text(shown.clone()).font(k.ty.ui).color(k.c.text_base).fit(k).min_w(0.0).grow(1.0);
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
                _ => s.one.as_deref().map_or("None", |n| display(choices, n)).to_owned(),
            };
            held(menu_trigger(shown, "setting-choice", s.busy, k))
        }
        Some(Input::Role { .. }) => {
            let shown = match s.list.is_empty() {
                true => "Pick a role".to_owned(),
                false => s.list.join(", "),
            };
            held(menu_trigger(shown, "setting-choice", s.busy, k))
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
                .child(text(client::typed(&s.op.value)).font(k.ty.ui).color(k.c.text_base).wrap().key("setting-value"))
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
    !s.list.iter().any(|n| n == name) && s.family_holds(&[s.list.clone(), vec![name.to_owned()]].concat())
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
fn pick(st: &mut State, f: impl FnOnce(&mut Setting)) {
    if let Some(s) = find(st) {
        f(s);
        s.menu = false;
    }
}

/// The open menu over the setting: units, models to add, or the choices.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(s) = st
        .open()
        .filter_map(|s| match s {
            Screen::Setting(s) => Some(s),
            _ => None,
        })
        .last()
        .filter(|s| s.menu)
    else {
        return;
    };
    let mut menu = Menu::new("setting-menu").open(true).on_close(|st: &mut State| {
        if let Some(s) = find(st) {
            s.menu = false;
        }
    });
    let item = |label: &str, key: String, checked: bool, f: Box<dyn Fn(&mut Setting)>| {
        MenuItem::new(label).key(key).checked(checked).on_select(move |st: &mut State| pick(st, &f))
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
                menu = menu.item(item(&c.display, format!("setting-add-{}", c.name), false, f));
            }
        }
        Some(Input::Model { choices }) => {
            // What the menu shows is checked only once it holds a pick or a value it can show.
            let shown = s.picked || s.kept.is_none();
            let f = Box::new(|s: &mut Setting| {
                s.one = None;
                s.picked = true;
            });
            menu = menu.item(item("None", "setting-choice-none".into(), shown && s.one.is_none(), f));
            for c in choices {
                let name = c.name.clone();
                let f = Box::new(move |s: &mut Setting| {
                    s.one = Some(name.clone());
                    s.picked = true;
                });
                let on = shown && s.one.as_ref() == Some(&c.name);
                menu = menu.item(item(&c.display, format!("setting-choice-{}", c.name), on, f));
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
                        menu.item(item(name, format!("setting-choice-{name}"), on, f))
                    }
                };
            }
        }
        _ => return,
    }
    menu.build_overlay(k, layer);
}

pub(crate) fn view(s: &Setting, k: &Kit, back: bool, device: &Device) -> El {
    let mut body = col().w_full().px(16.0).pt(8.0).gap(8.0).child(control(s, k));
    if let Some(bound) = &s.op.bound {
        body = body.child(text(bound.clone()).font(k.ty.small).color(k.c.text_muted).wrap().key("setting-bound"));
    }
    if let Some(r) = &s.refused {
        body = body.child(text(r.clone()).font(k.ty.ui).color(k.c.danger.fg).wrap().key("setting-refused"));
    }
    let why = TextInput::new(&s.why).selection_color(crate::ui::theme::selection(k))
        .label("Why")
        .placeholder("Why are you changing it?")
        .width(None)
        .read_only(s.busy)
        .on_edit_opt(|st: &mut State| match st.top_mut() {
            Screen::Setting(s) => Some(&mut s.why),
            // Rune may ask after the screen has gone (t-1177): the event is dropped.
            _ => None,
        })
        .build(k)
        .key("setting-why");
    let mut buttons = row().w_full().flex_wrap().gap(8.0);
    if s.op.input.is_some() {
        buttons = buttons.child(
            Button::new("Set")
                .variant(ButtonVariant::Contrast)
                .disabled(s.busy)
                .on_press(|st: &mut State| write(st, false))
                .build(k)
                .key("setting-set"),
        );
    }
    if s.op.is_set() {
        buttons = buttons.child(
            Button::new("Use the default")
                .disabled(s.busy)
                .on_press(|st: &mut State| write(st, true))
                .build(k)
                .key("setting-clear"),
        );
    }
    body = body
        .child(why)
        .child(buttons)
        .child(
            text(format!("Default {}", client::typed(&s.op.default)))
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap(),
        );
    let mut out = col()
        .key("setting")
        .w_full()
        .h_full()
        .child(settings::head(&s.op.key, back, k))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(super::settings::column(body.pb(16.0), k, device)));
    if let Some(l) = &s.line {
        out = out.child(super::settings::column(note(l.clone(), k).w_full().key("setting-line"), k, device));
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

    /// Sets what the control holds with a why, and gives the value sent.
    fn set(rt: &mut rune::Runtime<State>, fake: &Fake) -> serde_json::Value {
        fill(rt, "setting-why", "test");
        click(rt, "setting-set");
        settled(rt);
        let (url, body) = sent(fake).pop().expect("a write was sent");
        assert_eq!(url, format!("{KEPT}/api/settings"));
        body["value"].clone()
    }

    fn held(rt: &mut rune::Runtime<State>) -> String {
        read(rt, |st| match st.top() {
            Screen::Setting(s) => s.value.text.clone(),
            _ => String::new(),
        })
    }

    #[test]
    fn the_thread_menu_and_the_steppers_are_44_point_glyphs() {
        let want = [("setting-less", "Less"), ("setting-more", "More"), ("thread-more", "Thread actions")];
        let fake = Arc::new(Fake::console());
        let setting = open(&fake, "settings-limits", "jobs.job_timeout_secs");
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
        assert!(sizes.iter().all(|(_, w, h)| *w >= 44.0 && *h >= 44.0), "under 44: {sizes:?}");
        for ((key, name), rt) in want.iter().zip(screens) {
            crate::ui::icons::assert_glyph(rt, key, name);
        }
    }

    #[test]
    fn a_number_steps_and_is_held_within_its_bound() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-limits", "jobs.job_timeout_secs");
        assert!(texts(&rt).contains(&"seconds".to_owned()), "the unit beside the number");
        click(&mut rt, "setting-more");
        assert_eq!(held(&mut rt), "7260", "a minute a step");
        click(&mut rt, "setting-less");
        click(&mut rt, "setting-less");
        assert_eq!(held(&mut rt), "7140");
        fill(&mut rt, "setting-value", "4");
        assert_eq!(set(&mut rt, &fake), json!(60), "below the bound goes as the bound");
        assert!(!has(&rt, "setting-refused"));
    }

    #[test]
    fn bytes_take_their_unit_from_a_menu() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-limits", "console.file_max_bytes");
        assert_eq!(held(&mut rt), "9.54");
        assert!(texts(&rt).contains(&"MB".to_owned()));
        compare(&mut rt, "setting-bytes-phone");
        // The value read, shown rounded, goes back as it was read.
        assert_eq!(set(&mut rt, &fake), json!(10_000_000));
        click(&mut rt, "setting-unit");
        assert!(has(&rt, "setting-unit-KB") && has(&rt, "setting-unit-MB"));
        assert!(!has(&rt, "setting-unit-GB"), "a unit past the bound is not offered");
        click(&mut rt, "setting-unit-KB");
        fill(&mut rt, "setting-value", "2");
        assert_eq!(set(&mut rt, &fake), json!(2048));
    }

    #[test]
    fn models_are_removed_and_added_at_the_foot() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        let shown = texts(&rt);
        assert!(shown.contains(&"GPT-6.1 Terra".to_owned()) && shown.contains(&"Claude Sonnet 5.5".to_owned()));
        assert!(has(&rt, "setting-bound"), "the bound's words stay under the list");
        compare(&mut rt, "setting-models-phone");
        click(&mut rt, "setting-remove-fiber/codex/gpt-6.1-terra");
        click(&mut rt, "setting-add");
        assert!(!has(&rt, "setting-add-claude-sonnet-5-5"), "a model already listed is not offered");
        click(&mut rt, "setting-add-claude-opus-5-5");
        assert_eq!(set(&mut rt, &fake), json!(["claude-sonnet-5-5", "claude-opus-5-5"]));
    }

    #[test]
    fn model_handle_has_a_44_point_target() {
        let fake = Arc::new(Fake::console());
        let rt = open(&fake, "settings-models", "models.fix");
        let e = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some("setting-models-handle-fiber/codex/gpt-6.1-terra"))
            .expect("model handle");
        assert!(e.rect[2] >= 44.0 && e.rect[3] >= 44.0, "handle rect: {:?}", e.rect);
    }

    #[test]
    fn model_handle_has_a_44_point_target_on_ipad_and_mac() {
        for size in [(834.0, 1194.0), crate::ui_tests::MAC] {
            let fake = Arc::new(Fake::console());
            let mut rt = crate::ui_tests::runtime(&fake, crate::ui_tests::kept(KEPT), size);
            rt.update(|st, _| super::super::home::refresh(st));
            crate::ui_tests::until(&mut rt, crate::ui_tests::home_settled);
            rt.update(|st, _| super::super::settings::open(st));
            crate::ui_tests::until(&mut rt, |st| matches!(st.top(), Screen::Settings(s) if s.read.is_some()));
            click(&mut rt, "settings-models");
            reach(&mut rt, "setting-models.fix");
            click(&mut rt, "setting-models.fix");
            let e = crate::ui_tests::element(&rt, "setting-models-handle-fiber/codex/gpt-6.1-terra").expect("model handle");
            assert!(e.rect[2] >= 44.0 && e.rect[3] >= 44.0, "{size:?}: {:?}", e.rect);
        }
    }

    #[test]
    fn model_handle_does_not_cover_its_words_or_remove_button() {
        let fake = Arc::new(Fake::console());
        let rt = open(&fake, "settings-models", "models.fix");
        let all = crate::ui_tests::on_screen(&rt);
        let handle = all.iter().find(|e| e.key.as_deref() == Some("setting-models-handle-fiber/codex/gpt-6.1-terra")).unwrap();
        let remove = all.iter().find(|e| e.key.as_deref() == Some("setting-remove-fiber/codex/gpt-6.1-terra")).unwrap();
        let words = all.iter().find(|e| e.text.as_deref() == Some("GPT-6.1 Terra")).unwrap();
        assert!(handle.rect[0] + handle.rect[2] <= words.rect[0], "handle {:?}, words {:?}", handle.rect, words.rect);
        assert!(handle.rect[0] + handle.rect[2] <= remove.rect[0], "handle {:?}, remove {:?}", handle.rect, remove.rect);
    }

    #[test]
    fn dragging_the_handle_reorders_the_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        let first = crate::ui_tests::element(&rt, "setting-models-handle-fiber/codex/gpt-6.1-terra").unwrap().rect;
        let second = crate::ui_tests::element(&rt, "setting-models-handle-claude-sonnet-5-5").unwrap().rect;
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
        assert_eq!(set(&mut rt, &fake), json!(["claude-sonnet-5-5", "fiber/codex/gpt-6.1-terra"]));
    }

    #[test]
    fn the_handle_reorders_the_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        click(&mut rt, "setting-models-handle-fiber/codex/gpt-6.1-terra");
        rt.key(KeyEvent { key: Key::Down, mods: Mods { alt: true, ..Mods::default() } });
        rt.frame(1.0 / 60.0);
        assert_eq!(set(&mut rt, &fake), json!(["claude-sonnet-5-5", "fiber/codex/gpt-6.1-terra"]));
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
    fn a_roles_model_of_none_sends_an_empty_list() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "roles.surveyor.model");
        assert!(texts(&rt).contains(&"Claude Opus 5.5".to_owned()));
        click(&mut rt, "setting-choice");
        click(&mut rt, "setting-choice-none");
        assert!(!has(&rt, "setting-choice-none"), "the menu closes on a pick");
        assert_eq!(set(&mut rt, &fake), json!([]));
        click(&mut rt, "setting-choice");
        click(&mut rt, "setting-choice-gemini-4-pro");
        assert_eq!(set(&mut rt, &fake), json!(["gemini-4-pro"]));
    }

    #[test]
    fn a_role_is_picked_from_the_configured_roles() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-limits", "alerts.host");
        click(&mut rt, "setting-choice");
        for role in ["surveyor", "flywheel", "switchyard", "design"] {
            assert!(has(&rt, &format!("setting-choice-{role}")), "{role} offered");
        }
        // The setting holds "switchyard": a pick adds a copy, in the order picked.
        click(&mut rt, "setting-choice-flywheel");
        assert!(has(&rt, "setting-choice-design"), "the menu stays open for the next pick");
        press(&mut rt, Key::Escape);
        assert_eq!(set(&mut rt, &fake), json!(["switchyard", "flywheel"]));
        // Taking the first one off leaves the second, which goes as its name.
        let mut rt = open(&fake, "settings-limits", "alerts.host");
        click(&mut rt, "setting-choice");
        click(&mut rt, "setting-choice-flywheel");
        click(&mut rt, "setting-choice-switchyard");
        press(&mut rt, Key::Escape);
        assert_eq!(set(&mut rt, &fake), json!("flywheel"), "one role goes as its name");
        // The last one cannot be taken off.
        let mut rt = open(&fake, "settings-limits", "alerts.host");
        click(&mut rt, "setting-choice");
        click(&mut rt, "setting-choice-switchyard");
        press(&mut rt, Key::Escape);
        assert_eq!(set(&mut rt, &fake), json!("switchyard"), "the last one stays on");
    }

    #[test]
    fn one_role_replaces_the_one_held() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-limits", "console.yardd_replies_to");
        click(&mut rt, "setting-choice");
        click(&mut rt, "setting-choice-flywheel");
        assert!(!has(&rt, "setting-choice-design"), "the menu closes on a pick");
        assert_eq!(set(&mut rt, &fake), json!("flywheel"));
    }

    /// A setting as the console reads it, with `value` and `input`.
    fn made(value: serde_json::Value, bound: &str, input: serde_json::Value) -> Setting {
        let op = json!({"key": "k", "value": value, "default": value, "bound": bound, "input": input});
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
        assert!(s.held().is_err(), "nothing is sent for the tiers unless the owner replaces them");
        s.picked = true;
        s.one = None;
        assert_eq!(s.held(), Ok(json!([])), "None replaces them");
        // One model, and none, are what the menu shows.
        assert_eq!(made(json!(["b"]), "models", input.clone()).held(), Ok(json!(["b"])));
        assert_eq!(made(json!([]), "models", input).held(), Ok(json!([])));
    }

    #[test]
    fn the_menu_of_models_never_offers_what_a_role_s_value_would_lose() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "roles.surveyor.model");
        click(&mut rt, "setting-choice");
        assert!(has(&rt, "setting-choice-none"));
        // One model is shown checked and replaced by a pick.
        click(&mut rt, "setting-choice-gemini-4-pro");
        assert_eq!(set(&mut rt, &fake), json!(["gemini-4-pro"]));
    }

    #[test]
    fn a_byte_value_out_of_bound_goes_as_the_bound() {
        let input = json!({"kind": "bytes", "min": 1024, "max": 1_048_576});
        // A file may hold one: config load takes file_max_bytes = 5.
        let s = made(json!(5), "1024 to 1048576", input.clone());
        assert_eq!(s.held(), Ok(json!(1024)));
        let s = made(json!(2_000_000), "1024 to 1048576", input.clone());
        assert_eq!(s.held(), Ok(json!(1_048_576)));
        assert_eq!(made(json!(4096), "1024 to 1048576", input).held(), Ok(json!(4096)));
    }

    #[test]
    fn off_is_held_and_stepped_to() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-limits", "service.lane_wait_move_secs");
        fill(&mut rt, "setting-value", "300");
        click(&mut rt, "setting-less");
        assert_eq!(held(&mut rt), "0", "down from the least is off");
        click(&mut rt, "setting-more");
        assert_eq!(held(&mut rt), "300", "up from off is the least");
        fill(&mut rt, "setting-value", "100");
        assert_eq!(set(&mut rt, &fake), json!(300), "between off and the least goes as the least");
        fill(&mut rt, "setting-value", "0");
        assert_eq!(set(&mut rt, &fake), json!(0));
        // A setting with no off stays at its least.
        let mut rt = open(&fake, "settings-limits", "limits.git_timeout_secs");
        fill(&mut rt, "setting-value", "0");
        assert_eq!(set(&mut rt, &fake), json!(30));
    }

    /// Reads the list of models back from the control.
    fn listed(rt: &mut rune::Runtime<State>) -> Vec<String> {
        read(rt, |st| match st.top() {
            Screen::Setting(s) => s.list.clone(),
            _ => Vec::new(),
        })
    }

    #[test]
    fn an_author_list_keeps_a_family_each_review_list_lacks() {
        let fake = Arc::new(Fake::console());
        let mut rt = open(&fake, "settings-models", "models.fix");
        click(&mut rt, "setting-add");
        // The reviews' google models are the ones that must stay outside the authors.
        assert!(!has(&rt, "setting-add-gemini-4-pro"), "it would leave the small review no family outside");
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
        assert_eq!(listed(&mut rt), ["gemini-4-pro", "claude-opus-5-5"], "its removal is not offered");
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
        let kinds = ["png", "jpeg", "webp", "gif", "pdf", "html", "svg", "markdown", "csv", "json", "text"];
        for kind in kinds {
            click(&mut rt, &format!("setting-kind-{kind}"));
        }
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Setting(s) if s.list == ["text"])));
        click(&mut rt, "setting-kind-pdf");
        assert_eq!(set(&mut rt, &fake), json!(["pdf", "text"]), "in the order of the choices");
    }

    #[test]
    fn a_tiered_step_shows_its_tiers_under_its_name() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        click(&mut rt, "settings-models");
        assert!(has(&rt, "setting-group-models.review"));
        assert!(!has(&rt, "setting-models.review"), "the step has no row of its own");
        for tier in ["small", "normal", "deep"] {
            assert!(has(&rt, &format!("setting-models.review.{tier}")));
        }
        assert!(!has(&rt, "setting-group-models.fix"), "an untiered step is one row");
    }
}
