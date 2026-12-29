//! A repo's standing report whole (console-api.md, "Standing reports"): the byline, the verdict,
//! the path when it has one, the findings, each opening to its reasoning, and the folded detail.

use std::collections::BTreeSet;

use rune::{El, col, el, row, text};
use rune_kit::markdown::MissingImage;
use rune_kit::{Kit, Markdown};

use super::{Read, failed, standings};
use crate::client::reports::{self, Figure, Finding, State as Status};
use crate::ui::reports::{OLD, state_mark};
use crate::ui::settings::heading;
use crate::ui::system_page::mark;
use crate::ui::{Device, Fit as _, State, home, links, when};

const DAY: i64 = 24 * 3_600_000;

pub(in crate::ui) struct Standing {
    pub(super) repo: String,
    title: String,
    pub(super) read: Read<Box<reports::Standing>>,
    pub(super) reading: bool,
    pub(super) request: u64,
    /// The findings (`finding-<i>`) and detail rows (`report-detail-<i>`) opened.
    opened: BTreeSet<String>,
}

impl Standing {
    pub(super) fn new(repo: &str, title: &str) -> Self {
        Standing {
            repo: repo.to_owned(),
            title: title.to_owned(),
            read: Read::Loading,
            reading: false,
            request: 0,
            opened: BTreeSet::new(),
        }
    }

    /// The report's title: the list's until it is read, then its own.
    pub(super) fn title(&self) -> &str {
        match &self.read {
            Read::Ready(r) => &r.title,
            _ => &self.title,
        }
    }
}

/// Opens or folds the finding or detail row `key` of `repo`'s report.
fn toggle(st: &mut State, repo: &str, key: &str) {
    for s in standings(st) {
        if s.repo == repo && !s.opened.remove(key) {
            s.opened.insert(key.to_owned());
        }
    }
}

/// "On track", "At risk" or "Off track".
fn verdict(state: Status) -> &'static str {
    match state {
        Status::Good => "On track",
        Status::Watch => "At risk",
        Status::Bad => "Off track",
    }
}

/// "Written by Flywheel, 2 Dec 11:40", and ", written 3 days ago" once it is old.
pub(super) fn byline(by: &str, at: i64, now: i64) -> String {
    let mut out = format!("Written by {}, {}", home::name(by), when(at));
    if now - at > OLD {
        let days = (now - at) / DAY;
        let s = if days == 1 { "" } else { "s" };
        out.push_str(&format!(", written {days} day{s} ago"));
    }
    out
}

/// A figure as one reads it: "26 checks", "1.9 parks a merge", "80%".
pub(super) fn figure(f: &Figure) -> String {
    let n = if f.value.fract() == 0.0 {
        format!("{}", f.value as i64)
    } else {
        // As the report's owner wrote it: 0.04 is not 0.0.
        format!("{}", f.value)
    };
    match f.unit.as_str() {
        "" => n,
        "%" => format!("{n}%"),
        u => format!("{n} {u}"),
    }
}

fn markdown(words: &str, repo: &str, key: &str, k: &Kit) -> El {
    let md = crate::ui::tables::build(
        Markdown::new(links::link(
            words,
            &links::Known::of(None, Some(repo), None),
        ))
        .html_as_text(true)
        .wrap_anywhere(true)
        .missing_image(MissingImage::AltText)
        .selectable(true)
        .on_link_tx(links::press),
        words,
        crate::ui::code::Doc::new(format!("report-{repo}-{key}")),
        k,
    );
    crate::ui::theme::select_tree(md, k)
}

/// A figure's history, a small bar per value, highest the full height.
fn history(series: &[f64], k: &Kit) -> El {
    let top = series.iter().cloned().fold(0.0, f64::max);
    let mut out = row().h(16.0).gap(1.0).items_end().a11y_hidden();
    for v in series {
        let h = if top > 0.0 {
            (v / top * 16.0) as f32
        } else {
            0.0
        };
        out = out.child(el().w(3.0).h(h.max(1.0)).fill(k.c.text_faint));
    }
    out
}

fn finding(f: &Finding, i: usize, s: &Standing, k: &Kit) -> El {
    let key = format!("finding-{i}");
    let open = s.opened.contains(&key);
    let mut head = row()
        .key(key.clone())
        .w_full()
        .gap(10.0)
        .center_y()
        .role("button")
        .label(f.claim.clone())
        .child(mark(state_mark(f.state), k))
        .child(
            text(f.claim.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .grow(1.0)
                .min_w(0.0)
                .fit(k),
        );
    if let Some(fig) = &f.figure {
        head = head.child(
            text(figure(fig))
                .font(k.ty.small_medium)
                .color(k.c.text_base),
        );
        if fig.series.len() > 1 {
            head = head.child(history(&fig.series, k));
        }
    }
    let (repo, pressed) = (s.repo.clone(), key.clone());
    head = head.on_press(move |st: &mut State| toggle(st, &repo, &pressed));
    let doing = match &f.doing {
        Some(d) => el()
            .key(format!("{key}-doing"))
            .w_full()
            .min_w(0.0)
            .pl(24.0)
            .child(markdown(
                &format!("Doing: {d}"),
                &s.repo,
                &format!("{key}-doing"),
                k,
            )),
        None => text("Nothing to change.")
            .font(k.ty.small)
            .color(k.c.text_muted)
            .pl(24.0)
            .w_full()
            .fit(k),
    };
    let mut out = col()
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .child(head)
        .child(doing);
    if open {
        out = out.child(
            el().key(format!("{key}-body"))
                .w_full()
                .min_w(0.0)
                .pl(24.0)
                .child(markdown(&f.body, &s.repo, &format!("{key}-body"), k)),
        );
    }
    out
}

fn detail(d: &reports::Detail, i: usize, s: &Standing, k: &Kit) -> El {
    let key = format!("report-detail-{i}");
    let open = s.opened.contains(&key);
    let (repo, pressed) = (s.repo.clone(), key.clone());
    let head = home::press_row(key.clone(), d.name.clone(), move |st| {
        toggle(st, &repo, &pressed)
    })
    .child(crate::ui::icons::fold(
        open,
        k.ty.small.size,
        k.c.text_muted,
    ))
    .child(
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                text(d.name.clone())
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base)
                    .w_full()
                    .fit(k),
            )
            .child(
                text(d.summary.clone())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .w_full()
                    .fit(k),
            ),
    );
    let mut out = col().w_full().child(head);
    if open {
        out = out.child(
            el().key(format!("{key}-body"))
                .w_full()
                .min_w(0.0)
                .px(16.0)
                .pb(8.0)
                .child(markdown(&d.body, &s.repo, &format!("{key}-body"), k)),
        );
    }
    out
}

fn path(stages: &[reports::Stage], k: &Kit) -> El {
    let mut out = col().w_full().px(16.0).py(4.0).gap(6.0);
    for s in stages {
        let mut words = s.name.clone();
        if let Some(n) = &s.note {
            words = format!("{words}: {n}");
        }
        let dot = el().w(10.0).h(10.0).radius(5.0);
        let dot = if s.here {
            dot.fill(k.c.text_accent)
        } else {
            dot.border(1.0, k.c.text_faint)
        };
        let mut line = row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(dot.a11y_hidden())
            .child(
                text(words)
                    .font(if s.here { k.ty.ui_medium } else { k.ty.ui })
                    .color(if s.here {
                        k.c.text_base
                    } else {
                        k.c.text_muted
                    })
                    .grow(1.0)
                    .min_w(0.0)
                    .fit(k),
            );
        if s.here {
            line = line.child(text("Now").font(k.ty.small_medium).color(k.c.text_accent));
        }
        out = out.child(line);
    }
    out
}

pub(super) fn view(s: &Standing, k: &Kit, device: &Device) -> El {
    let r = match &s.read {
        Read::Loading => return col(),
        Read::Failed => return failed(k),
        Read::Ready(r) => r,
    };
    let now = (device.now)();
    let mut out = col()
        .w_full()
        .child(
            text(byline(&r.by, r.at, now))
                .key("report-byline")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .px(16.0)
                .pt(8.0)
                .w_full()
                .fit(k),
        )
        .child(
            row()
                .key("report-verdict")
                .w_full()
                .px(16.0)
                .py(12.0)
                .gap(10.0)
                .center_y()
                .child(mark(state_mark(r.verdict.state), k))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(verdict(r.verdict.state))
                                .font(k.ty.body_medium)
                                .color(k.c.text_base)
                                .w_full()
                                .fit(k),
                        )
                        .child(
                            text(r.verdict.line.clone())
                                .font(k.ty.ui)
                                .color(k.c.text_base)
                                .w_full()
                                .fit(k),
                        ),
                ),
        );
    if !r.path.is_empty() {
        out = out.child(heading("Path", k)).child(path(&r.path, k));
    }
    if !r.findings.is_empty() {
        out = out.child(heading("Findings", k));
        for (i, f) in r.findings.iter().enumerate() {
            out = out.child(finding(f, i, s, k));
        }
    }
    if !r.detail.is_empty() {
        out = out.child(heading("Detail", k));
        for (i, d) in r.detail.iter().enumerate() {
            out = out.child(detail(d, i, s, k));
        }
    }
    out
}
