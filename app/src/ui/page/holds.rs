//! What the reader holds on a page whose parts share rows: the columns held to one value, the
//! figures each part shows for them, the line above the parts that clears them, and the marks
//! that are pressed to hold one (`yard/docs/design/pages.md`, "Pressing a bar, a slice or a row to filter").
//! Edit it for how a press filters; how rows are grouped is in `client/page/shared.rs`.

use std::rc::Rc;

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Draw, PageView, walk, weak, wrapped};
use crate::client::page::{Hold, Part, filters, narrows};
use crate::ui::theme::page_heading;
use crate::ui::{icons, post_actions};

/// The least height of a pressed row, legend entry or chip on the Mac; elsewhere it is
/// [`icons::TARGET`].
const MAC_TARGET: f32 = 28.0;

pub(super) fn target() -> f32 {
    if post_actions::phone() {
        icons::TARGET
    } else {
        MAC_TARGET
    }
}

/// The value a pointer picks at a point of a mark's element, or None for none.
type Pick = Box<dyn Fn(f32, f32) -> Option<String>>;

/// Makes a mark's element, standing for a value and read out as its words, a button. A pointer
/// holds what the pick says, when there is one, and a key or a screen reader the mark's value.
type Press = Box<dyn Fn(El, &str, String, Option<Pick>) -> El>;

/// Told which mark of a chart the pointer is over.
pub(super) type Hover<S> = Rc<dyn Fn(&mut S, Option<usize>)>;

/// The marks of a chart that stand for the values of one column.
pub(super) struct Marks {
    /// The value its column is held to.
    pub held: Option<String>,
    press: Press,
}

impl Marks {
    /// Whether another value than `name` is held.
    pub(super) fn dims(&self, name: &str) -> bool {
        self.held.as_deref().is_some_and(|held| held != name)
    }

    /// `el` as the button of `value`, read out as `said`.
    pub(super) fn press(&self, el: El, value: &str, said: String) -> El {
        (self.press)(el, value, said, None)
    }

    /// The same for a mark that is not a rectangle, whose element may lie over others.
    pub(super) fn press_at(&self, el: El, value: &str, said: String, pick: Pick) -> El {
        (self.press)(el, value, said, Some(pick))
    }
}

/// Whether the bars, slices or rows of a part can be pressed.
pub(super) fn pressable(part: &Part) -> bool {
    let marked = matches!(
        part,
        Part::BarChart { .. } | Part::DonutChart { .. } | Part::Table { by: Some(_), .. }
    );
    marked && filters(part)
}

fn any(parts: &[Part], is: fn(&Part) -> bool) -> bool {
    let mut found = false;
    walk(parts, "", &mut |part, _| found |= is(part));
    found
}

impl PageView {
    /// Holds a column to a value, moves its hold there, or lets go of the one pressed again.
    fn press(&mut self, hold: Hold) {
        let same = |h: &Hold| h.of == hold.of && h.column == hold.column;
        match self.holds.iter().position(same) {
            Some(i) if self.holds[i] == hold => {
                self.holds.remove(i);
            }
            Some(i) => self.holds[i] = hold,
            None => self.holds.push(hold),
        }
        self.filter();
    }

    /// Lets go of values no longer in the rows, and groups each part's matching rows again.
    pub(super) fn filter(&mut self) {
        let page = &self.page;
        self.holds.retain(|hold| page.has(hold));
        self.filtered.clear();
        if self.holds.is_empty() {
            return;
        }
        let (holds, filtered) = (&self.holds, &mut self.filtered);
        walk(&page.parts, &self.root, &mut |part, at| {
            if let Some(part) = page.held(part, holds) {
                filtered.insert(at.to_owned(), part);
            }
        });
    }
}

impl<S: 'static, F, G> Draw<'_, S, F, G>
where
    F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
    G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
{
    /// The value `column` of the rows `of` is held to, for a part that holds change.
    pub(super) fn held(
        &self,
        part: &Part,
        of: &Option<String>,
        column: &Option<String>,
    ) -> Option<&str> {
        let (of, column) = (of.as_ref()?, column.as_ref()?);
        let mut holds = (self.get)(self.s).holds.iter();
        let hold = holds.find(|hold| hold.of == *of && hold.column == *column)?;
        filters(part).then_some(hold.value.as_str())
    }

    /// The marks of `part` for the values of `column`, or None when they cannot be pressed.
    pub(super) fn marks(
        &self,
        part: &Part,
        of: &Option<String>,
        column: &Option<String>,
    ) -> Option<Marks> {
        if !pressable(part) {
            return None;
        }
        let held = self.held(part, of, column).map(str::to_owned);
        let (of, column) = (of.clone()?, column.clone()?);
        let get_mut = self.get_mut;
        let now = held.clone();
        let press: Press = Box::new(move |el, value, said, pick| {
            let hold = Hold {
                of: of.clone(),
                column: column.clone(),
                value: value.to_owned(),
            };
            el.role("button")
                .label(said)
                .checked(now.as_deref() == Some(value))
                .focusable(true)
                .press_on_return()
                .on_press(move |s: &mut S, tx: &mut Tx| {
                    let mut hold = hold.clone();
                    if let (Some(pick), Some(point)) = (&pick, tx.press_point()) {
                        let Some(value) = pick(point.x, point.y) else {
                            return;
                        };
                        hold.value = value;
                    }
                    get_mut(s).press(hold);
                })
        });
        Some(Marks { held, press })
    }

    /// The held values that leave rows out of any of `parts`, to stand beside their title.
    fn held_names(&self, parts: &[&Part]) -> Option<String> {
        let holds = (self.get)(self.s).holds.iter();
        let names: Vec<&str> = holds
            .filter(|hold| parts.iter().any(|part| narrows(part, hold)))
            .map(|hold| hold.value.as_str())
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    }

    /// `title` with what `parts` are held to beside it, or under it when it leaves no room.
    pub(super) fn held_title(&self, parts: &[&Part], title: El, width: f32) -> El {
        let Some(names) = self.held_names(parts) else {
            return title;
        };
        let k = self.k;
        let names = text(names).font(k.ty.small).color(k.c.text_weak).truncate();
        let left = self.width - width - 8.0;
        if left >= 64.0 {
            row()
                .w_full()
                .min_w(0.0)
                .gap(8.0)
                .center_y()
                .child(title)
                .child(names.max_w(left))
        } else {
            col()
                .w_full()
                .min_w(0.0)
                .child(title)
                .child(names.max_w(self.width))
        }
    }

    /// The heading `title`, which names the holds of the charts and tables under it that have no
    /// title of their own.
    pub(super) fn held_heading(&self, title: &str) -> El {
        let font = page_heading(self.k);
        let words = wrapped(title.to_owned()).font(font);
        let words = words.color(self.k.c.text_base).role("heading");
        let untitled = |part: &&Part| {
            matches!(
                part,
                Part::Table { .. }
                    | Part::BarChart { label: None, .. }
                    | Part::LineChart { label: None, .. }
                    | Part::DonutChart { label: None, .. }
            )
        };
        let under = self.after.iter();
        let under = under.take_while(|part| !matches!(part, Part::Heading { .. }));
        let under: Vec<&Part> = under.filter(untitled).collect();
        let width = rune::text::measure(title, &[], font, None).0;
        self.held_title(&under, words, width)
    }

    /// Where among the page's own `parts` the line of held values stands, when it has one.
    pub(super) fn hold_line_at(&self, parts: &[Part], at: &str) -> Option<usize> {
        let view = (self.get)(self.s);
        if at != view.root || (view.holds.is_empty() && !any(parts, pressable)) {
            return None;
        }
        parts
            .iter()
            .position(|part| any(std::slice::from_ref(part), filters))
    }

    /// Each held value, pressed to let go of it, or how to hold one. Its height never changes.
    pub(super) fn hold_line(&self) -> El {
        let (k, get_mut, target) = (self.k, self.get_mut, target());
        let view = (self.get)(self.s);
        let mut line = row()
            .key(format!("{}.holds", view.root))
            .w_full()
            .min_w(0.0)
            .min_h(target)
            .gap(8.0)
            .center_y();
        if view.holds.is_empty() {
            return line.child(weak("Press a bar or a row to filter", k));
        }
        let mut chips = row().gap(8.0).center_y();
        for (i, hold) in view.holds.iter().enumerate() {
            let pressed = hold.clone();
            chips = chips.child(
                row()
                    .key(format!("{}.hold.{i}", view.root))
                    .min_h(target)
                    .center_y()
                    .role("button")
                    .label(format!("Clear {}", hold.value))
                    .focusable(true)
                    .press_on_return()
                    .on_press(move |s: &mut S| get_mut(s).press(pressed.clone()))
                    .child(chip(&hold.value, k)),
            );
        }
        let all = Button::new("Show all")
            .variant(ButtonVariant::Ghost)
            .on_press(move |s: &mut S| {
                let view = get_mut(s);
                view.holds.clear();
                view.filter();
            })
            .build(k)
            .min_h(target)
            .press_on_return()
            .key(format!("{}.show-all", view.root));
        line = line.child(
            row()
                .key(format!("{}.chips", view.root))
                .min_w(0.0)
                .shrink()
                .scroll_x()
                .child(chips),
        );
        line.child(all)
    }

    /// Keeps which mark of the chart at `at` the pointer is over.
    pub(super) fn on_hover(&self, at: &str) -> Hover<S> {
        let (get_mut, at) = (self.get_mut, at.to_owned());
        Rc::new(move |s: &mut S, index| {
            let hovered = &mut get_mut(s).hovered;
            match index {
                Some(index) => hovered.insert(at.clone(), index),
                None => hovered.remove(&at),
            };
        })
    }
}

fn chip(value: &str, k: &Kit) -> El {
    row()
        .px(10.0)
        .py(2.0)
        .gap(4.0)
        .center_y()
        .radius(6.0)
        .fill(k.c.layer_02)
        .border(1.0, k.c.border_base)
        .child(
            text(value.to_owned())
                .font(k.ty.small)
                .color(k.c.text_base)
                .single_line()
                .a11y_hidden(),
        )
        .child(icons::mark(&icons::CLOSE, k.ty.small.size, k.c.text_base))
}
