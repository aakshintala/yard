//! A checked page's parts (`yard/docs/design/pages.md`), drawn in the app's theme. Generic over
//! the state that holds the [`PageView`]: the Pages screen (`pages.rs`), a post's page
//! (`thread/pages.rs`) and the opt-in inspection window. Tables are in `page/table.rs`, diagrams in
//! `page/graph.rs` and a part's name in `page/ask.rs`.

use std::collections::HashMap;
use std::rc::Rc;

use rune::shape::Shape;
use rune::{El, Tx, col, el, row};
use rune_kit::diff::{DiffState, DiffView, FileDiff};
use rune_kit::markdown::MissingImage;
use rune_kit::{
    BarChart, Button, ButtonVariant, Collapsible, ControlSize, Kit, LineChart, Markdown, ZoomPan,
};

use crate::client::page::{Figure, Format, Page, Part, Stat, Trend};
use crate::profile::Zone;
use crate::ui::theme::{page_heading, page_number, page_title, select_tree};
use present::{failed, fenced, figure_with_money, plain, titled, unfilled, weak, wrapped};

mod ask;
mod bars;
mod donut;
mod graph;
mod present;
mod sections;
mod stacked;
mod table;

/// Under this width, in points, bars lie flat.
const NARROW: f32 = 500.0;

/// What a chart shows when [`Draw::formatter`] cannot write its figures.
const TOO_CLOSE: &str = "These figures are too close together to chart";

/// Called with a part's name when "Ask about this" is pressed under it.
pub(crate) type Ask<S> = Rc<dyn Fn(&mut S, &mut Tx, &str)>;

/// A page and what the reader has done to it.
pub(crate) struct PageView {
    page: Page,
    /// Prefix for this page's controls, unique within its host.
    root: String,
    /// A line under a part that the last fill failed, by the part's place.
    notes: HashMap<String, String>,
    /// The folds pressed, by their place in the page.
    open: HashMap<String, bool>,
    /// Each diff part's rows, by its place.
    diffs: HashMap<String, DiffState>,
    /// What the reader has done to each table, by its place.
    tables: HashMap<String, table::TableUi>,
    /// Column and initial estimated height chosen when a table section first appears.
    sections: HashMap<String, (usize, f32)>,
    /// Last laid-out heights, for placing subsequent sections without overlaps.
    section_heights: HashMap<String, f32>,
    table_growth: HashMap<String, f32>,
    table_content_heights: HashMap<String, f32>,
    /// Hovered category in each chart.
    hovered: HashMap<String, usize>,
    /// The place of the diagram that is full screen, and how it is zoomed.
    full: Option<String>,
    zoom: ZoomPan,
    /// The address of the link pressed, until the host has shown it and asked.
    pub(crate) link: Option<String>,
}

/// What every part is drawn with.
struct Draw<'a, S, F, G> {
    s: &'a S,
    get: F,
    get_mut: G,
    k: &'a Kit,
    width: f32,
    zone: Zone,
    ask: Option<&'a Ask<S>>,
    panels: bool,
    in_panel: bool,
    table_extra: f32,
}

impl PageView {
    pub(crate) fn new(page: Page) -> PageView {
        let mut view = PageView {
            page,
            root: "page".into(),
            notes: HashMap::new(),
            open: HashMap::new(),
            diffs: HashMap::new(),
            tables: HashMap::new(),
            sections: HashMap::new(),
            section_heights: HashMap::new(),
            table_growth: HashMap::new(),
            table_content_heights: HashMap::new(),
            hovered: HashMap::new(),
            full: None,
            zoom: ZoomPan::default(),
            link: None,
        };
        view.prepare();
        view
    }

    /// Shows `page`, new figures for the same page, keeping what the reader has done.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn update(&mut self, page: Page) {
        self.page = page;
        self.prepare();
    }

    /// Says under each part named in `notes`, by its path as `parts[1].parts[0]`, what is wrong
    /// with the figures it still shows.
    pub(crate) fn set_notes(&mut self, notes: impl IntoIterator<Item = (String, String)>) {
        self.notes = notes
            .into_iter()
            .map(|(path, note)| {
                let mut at = self.root.clone();
                for n in path.split(|c: char| !c.is_ascii_digit()) {
                    if !n.is_empty() {
                        at = format!("{at}.{n}");
                    }
                }
                (at, note)
            })
            .collect();
    }

    pub(crate) fn page(&self) -> &Page {
        &self.page
    }

    /// Whether one of its diagrams is over the whole window.
    pub(crate) fn diagram_open(&self) -> bool {
        self.full.is_some()
    }

    /// Closes what the page has open over the window: a diagram, or the question about a link.
    pub(crate) fn dismiss(&mut self) {
        self.full = None;
        self.link = None;
    }

    /// Gives the page its own control keys when several pages share a window.
    pub(crate) fn set_root(&mut self, root: String) {
        self.root = root;
        self.prepare();
    }

    fn prepare(&mut self) {
        self.diffs.clear();
        sections::prepare(&self.page.parts, &self.root, &mut self.sections);
        prepare(
            &self.page.parts,
            &self.root,
            &mut self.diffs,
            &mut self.tables,
        );
    }

    /// The diagram pressed, over the whole window of `size`: a layer for the host's root.
    pub(crate) fn full_screen<S: 'static, F, G>(
        s: &S,
        get: F,
        get_mut: G,
        k: &Kit,
        size: (f32, f32),
        safe: [f32; 4],
    ) -> Option<El>
    where
        F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
        G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
    {
        let view = get(s);
        let (nodes, edges) = graph::find(&view.page.parts, &view.root, view.full.as_deref()?)?;
        Some(graph::full_screen(
            nodes, edges, &view.zoom, get_mut, k, size, safe,
        ))
    }

    /// The page in `s`, `width` points wide, with "Ask about this" under every part when the host
    /// takes `ask`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn view<S: 'static, F, G>(
        s: &S,
        get: F,
        get_mut: G,
        k: &Kit,
        width: f32,
        zone: Zone,
        ask: Option<&Ask<S>>,
        show_title: bool,
        panels: bool,
    ) -> El
    where
        F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
        G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
    {
        let width = width.min(1200.0);
        let draw = Draw {
            s,
            get,
            get_mut,
            k,
            width,
            zone,
            ask,
            panels,
            in_panel: false,
            table_extra: 0.0,
        };
        let page = &get(s).page;
        let mut root = col().w_full().max_w(1200.0).min_w(0.0);
        if show_title {
            root = root.child(
                wrapped(page.title.clone())
                    .font(page_title(k))
                    .color(k.c.text_base)
                    .role("heading"),
            );
        }
        if let Some(note) = &page.note {
            root = root.child(col().max_w(720.0).pt(6.0).child(weak(note, k)));
        }
        root.children(draw.parts(&page.parts, &get(s).root))
    }
}

/// Calls `each` with every part and its place, through folds and timelines.
fn walk<'a>(parts: &'a [Part], at: &str, each: &mut impl FnMut(&'a Part, &str)) {
    for (i, part) in parts.iter().enumerate() {
        let at = format!("{at}.{i}");
        each(part, &at);
        match part {
            Part::Fold { parts, .. } => walk(parts, &at, each),
            Part::Timeline {
                items: Some(items), ..
            } => {
                for (j, event) in items.iter().enumerate() {
                    walk(&event.parts, &format!("{at}.{j}"), each);
                }
            }
            _ => (),
        }
    }
}

/// Each diff part's rows, wrapped so a long line never widens the page, and a state for each
/// table that has none yet.
fn prepare(
    parts: &[Part],
    at: &str,
    diffs: &mut HashMap<String, DiffState>,
    tables: &mut HashMap<String, table::TableUi>,
) {
    walk(parts, at, &mut |part, at| match part {
        Part::Diff { path, old, new, .. } => {
            let path = path.clone().unwrap_or_else(|| "text".into());
            let mut state = DiffState::new(vec![FileDiff::from_texts(path, old, new)]);
            state.set_wrap(true);
            diffs.insert(at.to_owned(), state);
        }
        Part::Table { .. } => {
            tables.entry(at.to_owned()).or_default();
        }
        _ => (),
    });
}

impl<S: 'static, F, G> Draw<'_, S, F, G>
where
    F: for<'a> Fn(&'a S) -> &'a PageView + Copy + 'static,
    G: for<'a> Fn(&'a mut S) -> &'a mut PageView + Copy + 'static,
{
    fn parts(&self, parts: &[Part], at: &str) -> Vec<El> {
        let mut result = Vec::new();
        let mut i = 0;
        while i < parts.len() {
            if let Some((layout, end)) = self.table_sections(parts, at, i) {
                result.push(layout);
                i = end;
                continue;
            }
            if self.panels
                && matches!(parts.get(i), Some(Part::Heading { .. }))
                && (matches!(parts.get(i + 1), Some(Part::Table { .. }))
                    || matches!(
                        parts.get(i + 1),
                        Some(
                            Part::BarChart { label: None, .. }
                                | Part::LineChart { label: None, .. }
                                | Part::DonutChart { label: None, .. }
                        )
                    ))
                && (i + 2 == parts.len() || matches!(parts.get(i + 2), Some(Part::Heading { .. })))
            {
                let Part::Heading { text } = &parts[i] else {
                    unreachable!()
                };
                let content = self.panel(&parts[i + 1], format!("{at}.{}", i + 1), Some(text));
                result.push(col().w_full().pt(16.0).child(content));
                i += 2;
                continue;
            }
            let part = &parts[i];
            let before = if matches!(part, Part::Heading { .. }) {
                32.0
            } else if i > 0 && matches!(parts[i - 1], Part::Heading { .. }) {
                8.0
            } else if self.panels
                && matches!(
                    part,
                    Part::Table { .. }
                        | Part::BarChart { .. }
                        | Part::LineChart { .. }
                        | Part::DonutChart { .. }
                )
            {
                16.0
            } else {
                20.0
            };
            let chart = |p: &Part| {
                matches!(
                    p,
                    Part::BarChart { .. } | Part::LineChart { .. } | Part::DonutChart { .. }
                )
            };
            let paired = self.width >= 696.0 && chart(part) && parts.get(i + 1).is_some_and(chart);
            let content = if paired {
                let width = (self.width - 16.0) / 2.0;
                let draw = Draw { width, ..*self };
                let pair = row()
                    .w_full()
                    .min_w(0.0)
                    .gap(16.0)
                    .child(
                        col()
                            .w(width)
                            .min_w(0.0)
                            .child(draw.part(part, format!("{at}.{i}"))),
                    )
                    .child(
                        col()
                            .w(width)
                            .min_w(0.0)
                            .child(draw.part(&parts[i + 1], format!("{at}.{}", i + 1))),
                    );
                i += 2;
                pair
            } else {
                i += 1;
                self.part(part, format!("{at}.{}", i - 1))
            };
            result.push(col().w_full().min_w(0.0).pt(before).child(content));
        }
        result
    }

    fn part(&self, part: &Part, at: String) -> El {
        self.panel(part, at, None)
    }

    fn panel(&self, part: &Part, at: String, heading: Option<&str>) -> El {
        let panel = self.panels
            && matches!(
                part,
                Part::Table { .. }
                    | Part::BarChart { .. }
                    | Part::LineChart { .. }
                    | Part::DonutChart { .. }
            );
        if !panel {
            return self.part_inner(part, at);
        }
        let inner = Draw {
            width: (self.width - 32.0).max(0.0),
            panels: false,
            in_panel: true,
            ..*self
        };
        let mut box_ = col()
            .w_full()
            .min_w(0.0)
            .padding(16.0)
            .gap(8.0)
            .fill(self.k.c.layer_01)
            .border(1.0, self.k.c.border_muted)
            .radius(10.0)
            .key(format!("{at}.panel"));
        if let Some(title) = heading {
            box_ = box_.child(
                wrapped(title.to_owned())
                    .font(self.k.text(rune::TextStyle::new(15.0, 600.0).lh(20.0)))
                    .color(self.k.c.text_base)
                    .role("heading"),
            );
        }
        box_.child(inner.part_inner(part, at))
    }

    fn part_inner(&self, part: &Part, at: String) -> El {
        let k = self.k;
        let titled = |label: &Option<String>, body: El, k: &Kit| {
            if self.in_panel {
                let mut all = col().w_full().gap(12.0);
                if let Some(label) = label {
                    all = all.child(
                        wrapped(label.clone())
                            .font(k.text(rune::TextStyle::new(15.0, 600.0).lh(20.0)))
                            .color(k.c.text_base),
                    );
                }
                all.child(body)
            } else {
                titled(label, body, k)
            }
        };
        let el = match part {
            Part::Empty { title, text } => {
                let label = match text {
                    Some(text) => format!("{title}. {text}"),
                    None => title.clone(),
                };
                let mut body = col()
                    .w_full()
                    .min_w(0.0)
                    .items_center()
                    .gap(4.0)
                    .label(label)
                    .child(
                        wrapped(title.clone())
                            .font(k.ty.ui_medium)
                            .color(k.c.text_weak),
                    );
                if let Some(text) = text {
                    body = body.child(weak(text, k));
                }
                body
            }
            Part::Heading { text: t } => wrapped(t.clone())
                .font(page_heading(k))
                .color(k.c.text_base)
                .role("heading"),
            Part::Text { text: t } => col()
                .max_w(720.0)
                .child(wrapped(t.clone()).font(k.ty.body).color(k.c.text_base)),
            Part::Note { text: t } => col().max_w(720.0).child(weak(t, k)),
            Part::Markdown { text } => col().max_w(720.0).child(self.markdown(text)),
            Part::Code { text, lang } => self.markdown(&fenced(text, lang.as_deref())),
            Part::Fold {
                title, open, parts, ..
            } => self.fold(title, open.unwrap_or(false), parts, &at),
            Part::Stats { items, error, .. } => match (items, error) {
                (_, Some(error)) => failed(error, k),
                (Some(items), None) => self.stats(items),
                (None, None) => failed("No figures", k),
            },
            Part::BarChart {
                label,
                horizontal,
                bars,
                labels,
                series,
                format,
                error,
                ..
            } => match (bars, labels.as_ref().zip(series.as_ref()), error) {
                (_, _, Some(error)) => titled(label, failed(error, k), k),
                (_, Some((labels, _)), None) if labels.is_empty() => {
                    titled(label, weak("No figures", k), k)
                }
                (_, Some((labels, series)), None) => titled(
                    label,
                    stacked::draw(
                        (labels, series),
                        *format,
                        self.zone,
                        horizontal == &Some(true) || self.width < NARROW,
                        (self.width, &at),
                        k,
                        ((self.get)(self.s).hovered.get(&at).copied(), {
                            let get_mut = self.get_mut;
                            let key = at.clone();
                            Rc::new(move |s: &mut S, index| {
                                if let Some(index) = index {
                                    get_mut(s).hovered.insert(key.clone(), index);
                                } else {
                                    get_mut(s).hovered.remove(&key);
                                }
                            })
                        }),
                    ),
                    k,
                ),
                (None, None, None) => titled(label, unfilled(k), k),
                (Some(bars), None, None) if bars.is_empty() => {
                    titled(label, weak("No figures", k), k)
                }
                (Some(bars), None, None) => 'chart: {
                    if horizontal != &Some(true)
                        && self.width >= NARROW
                        && let Some(drawing) =
                            bars::labelled(bars, *format, self.zone, self.width, &at, k)
                    {
                        break 'chart titled(label, drawing, k);
                    }
                    let Some(format) = self.formatter(*format, bars.iter().map(|b| b.value)) else {
                        break 'chart titled(label, failed(TOO_CLOSE, k), k);
                    };
                    let hover_at = at.clone();
                    let get_mut = self.get_mut;
                    let mut chart = BarChart::new(at.clone())
                        .bars(bars.iter().map(|b| (b.name.clone(), b.value as f32)))
                        .height(if self.width >= 600.0 { 200.0 } else { 160.0 })
                        .hovered((self.get)(self.s).hovered.get(&at).copied())
                        .on_hover(move |s: &mut S, index| {
                            let hovered = &mut get_mut(s).hovered;
                            if let Some(index) = index {
                                hovered.insert(hover_at.clone(), index);
                            } else {
                                hovered.remove(&hover_at);
                            }
                        })
                        .format(format);
                    if let Some(label) = label {
                        chart = chart.label(label.clone());
                    }
                    let horizontal = horizontal == &Some(true) || self.width < NARROW;
                    if horizontal {
                        chart = chart.horizontal();
                    }
                    // Rune's chart only speaks its label.
                    titled(label, bars::space_hover(chart.build(k), horizontal, k), k)
                }
            },
            Part::DonutChart {
                label,
                slices,
                format,
                error,
                ..
            } => match (slices, error) {
                (_, Some(error)) => titled(label, failed(error, k), k),
                (None, None) => titled(label, unfilled(k), k),
                (Some(slices), None) => {
                    titled(label, donut::draw(slices, *format, self.zone, k), k)
                }
            },
            Part::LineChart {
                label,
                labels,
                series,
                format,
                error,
                ..
            } => match (labels.as_ref().zip(series.as_ref()), error) {
                (_, Some(error)) => titled(label, failed(error, k), k),
                (None, None) => titled(label, unfilled(k), k),
                (Some((_, series)), None) if series.iter().all(|s| s.values.is_empty()) => {
                    titled(label, weak("No figures", k), k)
                }
                (Some((labels, series)), None) => 'chart: {
                    let values = series.iter().flat_map(|s| s.values.iter().copied());
                    let Some(format) = self.formatter(*format, values) else {
                        break 'chart titled(label, failed(TOO_CLOSE, k), k);
                    };
                    let hover_at = at.clone();
                    let get_mut = self.get_mut;
                    let mut chart = LineChart::new(at.clone())
                        .labels(labels.clone())
                        .hovered((self.get)(self.s).hovered.get(&at).copied())
                        .on_hover(move |s: &mut S, index| {
                            let hovered = &mut get_mut(s).hovered;
                            if let Some(index) = index {
                                hovered.insert(hover_at.clone(), index);
                            } else {
                                hovered.remove(&hover_at);
                            }
                        })
                        .format(format);
                    for s in series {
                        let values: Vec<f32> = s.values.iter().map(|v| *v as f32).collect();
                        chart = chart.series(s.name.clone(), values);
                    }
                    if let Some(label) = label {
                        chart = chart.label(label.clone());
                    }
                    // Rune's chart only speaks its label.
                    titled(label, chart.build(k), k)
                }
            },
            Part::Diff { .. } => {
                let (get, get_mut) = (self.get, self.get_mut);
                let (read, write) = (at.clone(), at.clone());
                DiffView::new(
                    move |s: &S| &get(s).diffs[&read],
                    move |s: &mut S| {
                        get_mut(s)
                            .diffs
                            .get_mut(&write)
                            .expect("every diff part has its rows")
                    },
                )
                .key(at.clone())
                .whole(true)
                .build(self.s, k)
            }
            Part::Timeline { items, error, .. } => match (items, error) {
                (_, Some(error)) => failed(error, k),
                (None, None) => unfilled(k),
                (Some(items), None) if items.is_empty() => weak("No events", k),
                (Some(items), None) => {
                    let mut list = col().w_full().gap(10.0).role("list");
                    for (j, event) in items.iter().enumerate() {
                        let mut entry = col()
                            .w_full()
                            .min_w(0.0)
                            .gap(4.0)
                            .role("listitem")
                            .child(weak(&event.when, k))
                            .child(
                                wrapped(event.title.clone())
                                    .font(k.ty.body)
                                    .color(k.c.text_base),
                            );
                        entry = entry.children(self.parts(&event.parts, &format!("{at}.{j}")));
                        list = list.child(entry);
                    }
                    list
                }
            },
            Part::Table { error, rows, .. } => match (rows, error) {
                (_, Some(error)) => failed(error, k),
                (None, None) => unfilled(k),
                (Some(_), None) => self.table(part, &at),
            },
            Part::Graph { nodes, edges, .. } => self.graph(nodes, edges, &at),
        };
        let note = (self.get)(self.s).notes.get(&at);
        let ask = self.ask.map(|ask| {
            let (ask, name) = (Rc::clone(ask), ask::name(part));
            row().w_full().justify_end().child(
                Button::new("Ask about this")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Regular)
                    .on_press(move |s: &mut S, tx: &mut Tx| ask(s, tx, &name))
                    .build(k)
                    .key(format!("ask.{at}")),
            )
        });
        col()
            .key(at)
            .w_full()
            .min_w(0.0)
            .child(el)
            .children(note.map(|note| col().w_full().pt(6.0).child(failed(note, self.k))))
            .children(ask)
    }

    fn markdown(&self, source: &str) -> El {
        // A press opens nothing: the host shows the address and asks first.
        let get_mut = self.get_mut;
        let markdown = Markdown::new(source)
            .scroll_wide(true)
            .html_as_text(true)
            .wrap_anywhere(true)
            .missing_image(MissingImage::AltText)
            .selectable(true)
            .on_link_tx(move |s: &mut S, url, _| get_mut(s).link = Some(url.to_string()))
            .build(self.k);
        select_tree(markdown, self.k)
    }

    fn fold(&self, title: &str, open: bool, parts: &[Part], at: &str) -> El {
        let open = *(self.get)(self.s).open.get(at).unwrap_or(&open);
        let get_mut = self.get_mut;
        let pressed = at.to_owned();
        let mut fold = Collapsible::new(title.to_owned(), open)
            .key(format!("fold.{at}"))
            .wrap()
            .on_toggle(move |s: &mut S| {
                get_mut(s).open.insert(pressed.clone(), !open);
            });
        if open {
            let inner = col().w_full().min_w(0.0);
            fold = fold.child(inner.children(self.parts(parts, at)));
        }
        fold.build(self.k)
    }

    fn stats(&self, items: &[Stat]) -> El {
        let k = self.k;
        let mut all = row().w_full().flex_wrap().gap(12.0);
        let capacity = ((self.width + 12.0) / 172.0).floor().max(1.0) as usize;
        let rows = items.len().div_ceil(capacity);
        let columns = items.len().div_ceil(rows.max(1)).max(1) as f32;
        let column_width = ((self.width - (columns - 1.0) * 12.0) / columns).max(0.0);
        for item in items {
            let whole = matches!(item.format, Some(Format::Money))
                && (matches!(&item.value, Figure::Number(n) if n.abs() >= 100.0)
                    || matches!(&item.trend, Some(Trend::Values(v)) if v.iter().any(|n| n.abs() >= 100.0)));
            let value = match &item.value {
                Figure::Text(t) => t.clone(),
                Figure::Number(n) => figure_with_money(*n, item.format, self.zone, whole),
                Figure::Query(_) | Figure::Shared(_) => "not filled".into(),
            };
            let mut stat = col()
                .w(column_width)
                .min_w(0.0)
                .gap(2.0)
                .child(weak(&item.label, k));
            let mut number = row()
                .min_w(0.0)
                .flex_wrap()
                .gap(8.0)
                .child(wrapped(value).font(page_number(k)).color(k.c.text_base));
            if let Some(Trend::Values(values)) = &item.trend
                && values.len() >= 2
            {
                let scale = values
                    .iter()
                    .fold(0.0_f64, |a, b| a.max(b.abs()))
                    .max(f64::MIN_POSITIVE);
                let scaled: Vec<f64> = values.iter().map(|v| v / scale).collect();
                let min = scaled.iter().copied().fold(f64::INFINITY, f64::min);
                let max = scaled.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let points: Vec<[f32; 2]> = scaled
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let x = 2.0 + 76.0 * i as f32 / (scaled.len() - 1) as f32;
                        let y = if min == max {
                            12.0
                        } else {
                            22.0 - (20.0 * (v - min) / (max - min)) as f32
                        };
                        [x, y]
                    })
                    .collect();
                let label = format!(
                    "{} trend: {}",
                    item.label,
                    values
                        .iter()
                        .map(|v| figure_with_money(*v, item.format, self.zone, whole))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                number = number.child(
                    el().w(80.0)
                        .h(24.0)
                        .key(format!("trend-{}", item.label))
                        .label(label)
                        .shape(Shape::new().view_box(80.0, 24.0).stroke(
                            points,
                            2.0,
                            k.c.text_base,
                        )),
                );
            }
            stat = stat.child(number);
            if let Some(hint) = &item.hint {
                stat = stat.child(weak(hint, k));
            }
            all = all.child(stat);
        }
        all
    }

    /// Writes a chart's figures. Rune's charts hold them as `f32`, too coarse for a time,
    /// so each figure is written from the page's own number; `None` when two that read
    /// differently become one `f32`.
    fn formatter(
        &self,
        format: Option<Format>,
        values: impl Iterator<Item = f64>,
    ) -> Option<impl Fn(f32) -> String + 'static> {
        let zone = self.zone;
        let values: Vec<f64> = values.collect();
        let whole =
            matches!(format, Some(Format::Money)) && values.iter().any(|v| v.abs() >= 100.0);
        let mut own: HashMap<u32, f64> = HashMap::new();
        for value in values {
            let first = *own.entry((value as f32).to_bits()).or_insert(value);
            if figure_with_money(first, format, zone, whole)
                != figure_with_money(value, format, zone, whole)
            {
                return None;
            }
        }
        Some(move |v: f32| {
            let value = own.get(&v.to_bits()).copied();
            figure_with_money(value.unwrap_or(f64::from(v)), format, zone, whole)
        })
    }
}

#[cfg(test)]
mod tests;
