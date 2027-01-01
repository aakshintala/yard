//! Page bars that are pressed to filter the page: one button a bar, its whole slot or row. Those
//! whose values fit are drawn by `bars.rs`; the dense and the flat ones are drawn here as Rune's
//! `BarChart` draws them, which reports no press. Edit it for how such a chart looks.

use rune::{El, TextStyle, col, el, row, text};
use rune_kit::Kit;

use super::bars::{dimmed, labelled, space_hover, whole_money};
use super::figure_with_money;
use super::holds::{Hover, Marks, target};
use crate::client::page::{Bar, Format};
use crate::profile::Zone;

pub(super) struct Chart<'a, S> {
    pub bars: &'a [Bar],
    /// The same bars with nothing held, which choose the layout.
    pub all: &'a [Bar],
    pub format: Option<Format>,
    pub zone: Zone,
    pub width: f32,
    pub at: &'a str,
    pub k: &'a Kit,
    pub marks: Marks,
    pub hovered: Option<usize>,
    pub on_hover: Hover<S>,
}

/// The most of a chart's width that its names, and its figures, may each take.
const COLUMN: f32 = 0.4;

/// A value axis from zero, its ends on whole steps. All but `unit` are in units.
struct Scale {
    unit: f64,
    low: f64,
    high: f64,
    step: f64,
}

impl Scale {
    fn new(bars: &[Bar]) -> Scale {
        // Divide the largest and the smallest figures, so that no span overflows or is lost.
        let largest = bars.iter().map(|b| b.value.abs()).fold(0.0, f64::max);
        let unit = match largest {
            l if l > 1e200 => 1e200,
            l if l > 0.0 && l < 1e-200 => 1e-200,
            _ => 1.0,
        };
        let values = || bars.iter().map(|b| b.value / unit);
        let low = values().fold(0.0, f64::min);
        let high = values().fold(0.0, f64::max);
        let high = if high == low { low + 1.0 } else { high };
        let raw = (high - low) / 4.0;
        let power = 10_f64.powi(raw.log10().floor() as i32);
        let steps = [1.0, 2.0, 5.0].into_iter().find(|s| raw / power <= *s);
        let step = power * steps.unwrap_or(10.0);
        Scale {
            unit,
            low: (low / step).floor() * step,
            high: (high / step).ceil() * step,
            step,
        }
    }

    /// Where `value` falls, 0 at the low end and 1 at the high one.
    fn part(&self, value: f64) -> f32 {
        let part = (value / self.unit - self.low) / (self.high - self.low);
        part.clamp(0.0, 1.0) as f32
    }

    fn ticks(&self) -> impl Iterator<Item = f64> {
        let first = (self.low / self.step).round() as i32;
        let last = (self.high / self.step).round() as i32;
        let ticks = (first..=last).map(|n| f64::from(n) * self.step * self.unit);
        // The step past the largest figure can be more than `f64` holds.
        ticks.filter(|t| t.is_finite())
    }
}

impl<S: 'static> Chart<'_, S> {
    pub(super) fn draw(self, flat: bool) -> El {
        if flat {
            return self.flat();
        }
        let (zone, width, at, k) = (self.zone, self.width, self.at, self.k);
        let marks = Some(&self.marks);
        labelled(self.bars, self.all, self.format, zone, width, at, k, marks)
            .unwrap_or_else(|| self.dense())
    }

    fn font(&self) -> TextStyle {
        let line = self.k.text_size(16.0);
        self.k.ty.small.lh(line).features("'tnum' 1")
    }

    fn figure(&self, value: f64) -> String {
        let whole = whole_money(self.bars, self.format) || whole_money(self.all, self.format);
        figure_with_money(value, self.format, self.zone, whole)
    }

    fn words(&self, words: impl Into<String>) -> El {
        let words = text(words.into()).font(self.font());
        words.color(self.k.c.text_weak).single_line()
    }

    /// `words` on one line, cut short when wider than `room`.
    fn cut(&self, words: &str, room: f32) -> El {
        match self.width_of(words) > room {
            true => self.words(words).w(room).truncate(),
            false => self.words(words),
        }
    }

    fn width_of(&self, words: &str) -> f32 {
        rune::text::measure(words, &[], self.font(), None).0.ceil()
    }

    /// `slot` as the button of bar `i`, and the colour of its bar.
    fn mark(&self, i: usize, slot: El) -> (El, rune::Color) {
        let bar = &self.bars[i];
        let over = self.hovered.filter(|&i| i < self.bars.len());
        let lit = self.marks.held.as_deref() == Some(bar.name.as_str()) || over == Some(i);
        let dims = !lit && (self.marks.held.is_some() || over.is_some());
        let ink = self.k.c.icon_accent;
        let hover = self.on_hover.clone();
        let slot = slot
            .key(format!("{}.mark.{i}", self.at))
            .on_hover(move |s: &mut S| hover(s, Some(i)));
        let said = format!("{}: {}", bar.name, self.figure(bar.value));
        let slot = self.marks.press(slot, &bar.name, said);
        (slot, if dims { dimmed(ink) } else { ink })
    }

    fn root(&self) -> El {
        let clear = self.on_hover.clone();
        col()
            .key(self.at.to_owned())
            .role("group")
            .w_full()
            .min_w(0.0)
            .gap(6.0)
            .on_hover_change(move |s: &mut S, inside, _| {
                if !inside {
                    clear(s, None);
                }
            })
    }

    /// Upright bars too narrow for their values, which an axis and the readout show instead.
    fn dense(&self) -> El {
        let k = self.k;
        let line = self.font().line_height;
        let height = if self.width >= 600.0 { 200.0 } else { 160.0 };
        let scale = Scale::new(self.bars);
        let top = |value: f64| (1.0 - scale.part(value)) * height;
        let ticks: Vec<(f64, String)> = scale.ticks().map(|t| (t, self.figure(t))).collect();
        // Room for the figures of every row too, so that a press does not move the bars.
        let all = Scale::new(self.all);
        let axis = all
            .ticks()
            .map(|t| self.figure(t))
            .chain(ticks.iter().map(|t| t.1.clone()))
            .map(|t| self.width_of(&t))
            .fold(0.0, f32::max)
            .min(self.width * COLUMN);
        let plot = (self.width - axis - 6.0).max(1.0);
        let n = self.bars.len();
        let band = plot / n as f32;

        let mut readout = row()
            .key(format!("{}.readout", self.at))
            .h(line)
            .gap(6.0)
            .center_y();
        if let Some(bar) = self.hovered.and_then(|i| self.bars.get(i)) {
            let value = self.words(self.figure(bar.value)).color(k.c.text_base);
            readout = readout.child(self.words(&bar.name)).child(value);
        }
        let mut chart = col().w_full().h(height + 4.0 + line);
        for (tick, figure) in ticks {
            let color = match tick == 0.0 && scale.low < 0.0 {
                true => k.c.border_base,
                false => k.c.border_weak,
            };
            let rule = el().absolute(axis + 6.0, top(tick)).w(plot).h(1.0);
            chart = chart.child(rule.fill(color).a11y_hidden()).child(
                col()
                    .absolute(0.0, top(tick) - line / 2.0)
                    .w(axis)
                    .items_end()
                    .child(self.cut(&figure, axis).a11y_hidden()),
            );
        }
        for (i, bar) in self.bars.iter().enumerate() {
            let left = axis + 6.0 + i as f32 * band;
            let (slot, fill) = self.mark(i, col().absolute(left, 0.0).w(band).h(height));
            let (zero, end) = (top(0.0), top(bar.value));
            chart = chart.child(
                slot.child(
                    el().key(format!("{}.bar.{i}", self.at))
                        .absolute(band * 0.15, zero.min(end))
                        .w(band * 0.7)
                        .h((zero - end).abs())
                        .fill(fill)
                        .a11y_hidden(),
                ),
            );
        }
        let every = n.div_ceil(12);
        for (i, bar) in self.bars.iter().enumerate().step_by(every) {
            let room = band * every as f32;
            let centre = axis + 6.0 + (i as f32 + 0.5) * band;
            let left = (centre - room / 2.0).clamp(0.0, (self.width - room).max(0.0));
            let name = self.cut(&bar.name, room);
            chart = chart.child(
                col()
                    .absolute(left, height + 4.0)
                    .w(room)
                    .items_center()
                    .child(name.a11y_hidden()),
            );
        }
        space_hover(self.root().child(readout).child(chart), false, k)
    }

    /// A row for each bar: its name, the bar from a zero they share, and its value.
    fn flat(&self) -> El {
        let k = self.k;
        let line = self.font().line_height;
        let scale = Scale::new(self.bars);
        let widest = |words: &mut dyn Iterator<Item = String>| {
            words.map(|w| self.width_of(&w)).fold(0.0, f32::max)
        };
        let names = widest(&mut self.bars.iter().map(|b| b.name.clone())).min(self.width * COLUMN);
        // A press changes the values, not where the bars start.
        let values = widest(
            &mut self
                .bars
                .iter()
                .chain(self.all)
                .map(|b| self.figure(b.value)),
        )
        .min(self.width * COLUMN);
        let track = (self.width - names - values - 14.0).max(1.0);
        let mut root = self.root().gap(0.0);
        for (i, bar) in self.bars.iter().enumerate() {
            let slot = row().w_full().min_h(target().max(line)).gap(8.0).center_y();
            let (slot, fill) = self.mark(i, slot);
            let (zero, end) = (scale.part(0.0) * track, scale.part(bar.value) * track);
            let name = match self.width_of(&bar.name) > names {
                true => self.words(&bar.name).truncate(),
                false => self.words(&bar.name),
            };
            let drawn = col().w(track).h(line).child(
                el().key(format!("{}.bar.{i}", self.at))
                    .absolute(zero.min(end), line * 0.15)
                    .w((zero - end).abs())
                    .h(line * 0.7)
                    .fill(fill),
            );
            let value = self.cut(&self.figure(bar.value), values);
            let value = value.color(k.c.text_base);
            root = root.child(
                slot.child(name.w(names).a11y_hidden()).child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .a11y_hidden()
                        .child(drawn)
                        .child(value),
                ),
            );
        }
        root
    }
}
