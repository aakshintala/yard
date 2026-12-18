//! A role's sheet, opened from Settings' Roles (console-api.md, "A role's sheet"; D-584-1): what
//! the role is doing and waits on, its threads with the owner, today's decisions and alerts, its
//! commitments, repo decisions and lessons. Read-only: the owner changes a lesson or a
//! commitment by a note to the role, which "Message <role>" at the foot opens.

use crate::ui::Fit as _;
use rune::{El, ScrollSpec, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::channel::{self, Place};
use super::settings::{heading, note};
use super::{Device, Screen, State, home, mark};
use crate::client::nav::Mark;
use crate::client::roles::{self, Role};
use crate::client::topics::Page;

pub struct Sheet {
    pub role: String,
    /// The address it was read from, which a thread opens on.
    origin: String,
    mark: Option<Mark>,
    picture: Option<String>,
    read: Read,
}

enum Read {
    Loading,
    /// The sheet, and the threads with the owner unless that read failed.
    Ready(Box<Role>, Option<Page>),
    Failed,
}

/// Opens `role`'s sheet and reads it and its threads with the owner.
pub fn open(st: &mut State, role: &str) {
    let Some(origin) = st.kept() else { return };
    let (mark, picture) = home::nav(st).map_or((None, None), |n| {
        (n.mark(role).cloned(), n.picture(role).map(str::to_owned))
    });
    super::push(
        st,
        Screen::Sheet(Sheet {
            role: role.to_owned(),
            origin: origin.clone(),
            mark,
            picture,
            read: Read::Loading,
        }),
    );
    let name = role.to_owned();
    super::run(
        st,
        move |f| {
            let sheet = roles::get(f, &origin, &name);
            (name.clone(), sheet, roles::threads(f, &origin, &name).ok())
        },
        |st, (name, sheet, threads), _| {
            for (_, s) in &mut st.screens {
                if let Screen::Sheet(s) = s
                    && s.role == name
                {
                    s.read = match &sheet {
                        Ok(role) => Read::Ready(Box::new(role.clone()), threads.clone()),
                        Err(_) => Read::Failed,
                    };
                }
            }
        },
    );
}

/// A line of the sheet: its words, and what is said of it under them.
fn item(words: String, detail: Option<String>, k: &Kit) -> El {
    let mut out = col()
        .w_full()
        .px(16.0)
        .py(6.0)
        .gap(2.0)
        .child(text(words).font(k.ty.ui).color(k.c.text_base).wrap());
    if let Some(d) = detail {
        out = out.child(text(d).font(k.ty.small).color(k.c.text_muted).wrap());
    }
    out
}

/// A part: its heading, then its lines, or "None".
fn part(out: El, title: &str, lines: Vec<El>, k: &Kit) -> El {
    let out = out.child(heading(title, k));
    if lines.is_empty() {
        return out.child(note("None", k));
    }
    out.children(lines)
}

fn body(s: &Sheet, role: &Role, threads: Option<&Page>, now: i64, k: &Kit) -> El {
    let mut out = col().w_full().pb(16.0);
    let doing = role.doing.as_deref().unwrap_or("None");
    out = out.child(item(
        format!("Doing: {doing}"),
        role.since.map(|at| format!("since {}", crate::time::ago(at, now))),
        k,
    ));
    let waiting = role
        .waiting
        .iter()
        .map(|w| item(w.clone(), None, k))
        .collect();
    out = part(out, "Waiting on", waiting, k);

    out = out.child(heading("Threads with you", k));
    match threads {
        None => out = out.child(note("Could not read it", k)),
        Some(p) if p.topics.is_empty() => out = out.child(note("None", k)),
        Some(p) => {
            let mut topics: Vec<_> = p.topics.iter().collect();
            topics.sort_by_key(|t| std::cmp::Reverse(t.last_at));
            for t in topics {
                let (origin, id, title) = (s.origin.clone(), t.id, t.title.clone());
                let open = move |st: &mut State| {
                    super::places::route(st, id, |st| {
                        super::thread::open(st, origin.clone(), id, title.clone());
                    });
                };
                out = out.child(
                    home::press_row(format!("sheet-thread-{}", t.id), t.title.clone(), open)
                        .child(
                            text(t.title.clone())
                                .font(k.ty.ui)
                                .color(k.c.text_base)
                                .grow(1.0)
                                .min_w(0.0)
                                .fit(k),
                        )
                        .child(
                            text(super::when(t.last_at))
                                .font(k.ty.small)
                                .color(k.c.text_muted),
                        ),
                );
            }
        }
    }

    let mut posts: Vec<_> = role
        .posts
        .iter()
        .filter(|p| p.kind == "decision" || p.kind == "alert")
        .collect();
    posts.sort_by_key(|p| std::cmp::Reverse(p.at));
    let today = posts
        .into_iter()
        .map(|p| {
            let mut detail = vec![super::when(p.at)];
            if p.kind == "alert" {
                detail.push("Alert".into());
            } else {
                detail.push("Decision".into());
                let d = p.decision.as_ref();
                if let Some(id) = d.and_then(|d| d.id.clone()) {
                    detail.push(id);
                }
                if let Some(by) = d.and_then(|d| d.ratified_by.as_deref()) {
                    detail.push(format!("ratified by {}", home::name(by)));
                }
            }
            item(p.lines.join("\n"), Some(detail.join(" · ")), k)
        })
        .collect();
    out = part(out, "Today", today, k);

    let commitments = role
        .commitments
        .iter()
        .map(|c| {
            let mut detail = Vec::new();
            if let Some(at) = c.fired_at {
                detail.push(format!("fired {}", crate::time::ago(at, now)));
            }
            if c.repeat {
                let fires = if c.fires == 1 { "fire" } else { "fires" };
                detail.push(format!("{} {fires}, {} tokens", c.fires, c.tokens));
            }
            let detail = (!detail.is_empty()).then(|| detail.join(" · "));
            item(format!("{}: {}", c.trigger, c.text), detail, k)
        })
        .collect();
    out = part(out, "Commitments", commitments, k);

    let decisions = role
        .repo_decisions
        .iter()
        .map(|d| {
            let mut detail = format!("{} · {}", d.repo, d.doc);
            if d.state == "lapsed" {
                detail += " · lapsed";
            }
            item(d.text.clone(), Some(detail), k)
        })
        .collect();
    out = part(out, "Repo decisions", decisions, k);

    let mut lessons: Vec<_> = role.lessons.iter().collect();
    lessons.sort_by_key(|l| l.created_at);
    let lessons = lessons
        .into_iter()
        .map(|l| {
            item(
                l.text.clone(),
                Some(format!("{} · {}", l.kind, l.scope.join(", "))),
                k,
            )
        })
        .collect();
    let title = format!("Lessons ({} changed this week)", role.lessons_changed_7d);
    part(out, &title, lessons, k)
}

pub fn view(s: &Sheet, k: &Kit, back: bool, device: &Device) -> El {
    let shown = home::name(&s.role);
    let mut bar = row().w_full().min_h(48.0).px(16.0).gap(8.0).center_y();
    if back {
        bar = bar.child(
            super::icons::back(k),
        );
    }
    bar = bar
        .child(mark::view(
            s.mark.as_ref(),
            s.picture.as_deref(),
            &s.role,
            24.0,
            false,
            k,
        ))
        .child(
            text(shown.clone())
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .grow(1.0)
                .min_w(0.0)
                .fit(k),
        );
    let content = match &s.read {
        Read::Loading => col().w_full(),
        Read::Failed => note("Could not read it", k),
        Read::Ready(role, threads) => body(s, role, threads.as_ref(), (device.now)(), k),
    };
    let role = s.role.clone();
    let foot = row().w_full().px(16.0).py(8.0).child(
        Button::new(format!("Message {shown}"))
            .variant(ButtonVariant::Outline)
            .on_press(move |st: &mut State| channel::open(st, Place::Role(role.clone())))
            .build(k)
            .key("sheet-message"),
    );
    col()
        .key("sheet")
        .w_full()
        .h_full()
        .child(bar)
        .child(
            col()
                .key("sheet-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(content),
        )
        .child(foot)
}

/// What the tests wait on: the sheet on top has its read.
#[cfg(test)]
pub(crate) fn settled(st: &State) -> bool {
    matches!(st.top(), Screen::Sheet(s) if !matches!(s.read, Read::Loading))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::when;
    use crate::ui_tests::{KEPT, PHONE, has, home_settled, kept, read, runtime, texts, until};

    /// `role`'s sheet on the iPhone, read.
    fn sheet(fake: &Arc<Fake>, role: &'static str) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(move |st, _| open(st, role));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Sheet(s) if !matches!(s.read, Read::Loading)),
        );
        rt
    }

    /// Where each of `words` is in what the screen shows; a missing one fails.
    fn places(rt: &Runtime<State>, words: &[&str]) -> Vec<usize> {
        let shown = texts(rt);
        words
            .iter()
            .map(|w| {
                shown
                    .iter()
                    .position(|t| t == w)
                    .unwrap_or_else(|| panic!("{w} in {shown:?}"))
            })
            .collect()
    }

    #[test]
    fn a_role_sheet_shows_each_part_in_order_with_its_words() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, "flywheel");
        // Two hours and a half minute after the role began its work.
        rt.update(|st, _| st.device.now = || 1796219760000 + 7_230_000);
        rt.frame(1.0 / 60.0);
        let decided = format!(
            "{} · Decision · D-56-1 · ratified by Surveyor",
            when(1796219880000)
        );
        let fired = "fired 1 hour ago".to_owned();
        let repeated = "fired 1 hour ago · 1 fire, 0 tokens".to_owned();
        let at = places(
            &rt,
            &[
                "Flywheel",
                "Doing: holding t-56 until t-38 lands",
                "since 2 hours ago",
                "Waiting on",
                "CI on t-41",
                "t-58's plan",
                "Threads with you",
                "Today",
                "D-56-1: hold t-56 until t-38 lands: both touch the dispatcher.",
                &decided,
                "t-38 parked twice on a merge conflict. Lane agent started.",
                "Red main on yard at the t-35 merge. Launches held; revert PR #47 opened.",
                "Box lane cap 3 → 4 while builds stay under 2 slots.",
                "Commitments",
                "ticket:t-38:merged: start t-56",
                "ticket:t-58:parked: ask surveyor whether the plan covers the git watcher",
                &fired,
                "ticket:*:parked:questions: read the questions and rule",
                &repeated,
                "Repo decisions",
                "A worker never writes to the store directly; it goes through yardd.",
                "example/yard · docs/design/worker.md · lapsed",
                "example/yard · docs/contracts.md",
                "Lessons (4 changed this week)",
                "command · always",
                "quirk · tool:gh",
                "fact · repo:example/fiber, ticket:t-38",
                "Message Flywheel",
            ],
        );
        assert!(at.windows(2).all(|w| w[0] < w[1]), "in order: {at:?}");
        let shown = texts(&rt);
        assert!(
            !shown.iter().any(|t| t.starts_with("Next free slots")),
            "a report is not one of today's decisions or alerts"
        );
        assert!(!shown.contains(&"None".to_owned()));
        // The threads with the owner, newest last post first.
        let threads: Vec<_> = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .filter_map(|e| e.key.filter(|k| k.starts_with("sheet-thread-")))
            .collect();
        assert_eq!(
            threads,
            ["sheet-thread-215", "sheet-thread-100", "sheet-thread-102"]
        );
        assert!(fake.written().is_empty(), "the sheet sends nothing");
    }

    #[test]
    fn an_empty_part_keeps_its_heading_and_reads_none() {
        let fake = Arc::new(Fake::console());
        let rt = sheet(&fake, "switchyard");
        let at = places(
            &rt,
            &[
                "Commitments",
                "Repo decisions",
                "Lessons (0 changed this week)",
            ],
        );
        let shown = texts(&rt);
        for i in at {
            assert_eq!(shown[i + 1], "None", "after {}", shown[i]);
        }
        // A decision with no id says only that it is one.
        places(&rt, &[&format!("{} · Decision", when(1796203800000))]);
    }

    #[test]
    fn threads_that_could_not_be_read_say_so_and_the_rest_shows() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics?role=flywheel", "{");
        let rt = sheet(&fake, "flywheel");
        let at = places(&rt, &["Threads with you", "Could not read it", "Today"]);
        assert!(at[0] + 1 == at[1] && at[1] < at[2], "{at:?}");
    }

    #[test]
    fn a_thread_opens_and_message_opens_the_direct_conversation() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, "flywheel");
        crate::ui_tests::tap(&mut rt, "sheet-thread-215");
        rt.frame(1.0 / 60.0);
        assert!(read(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 215)
        ));

        let mut rt = sheet(&fake, "flywheel");
        assert!(has(&rt, "sheet-message"));
        crate::ui_tests::tap(&mut rt, "sheet-message");
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| matches!(
            st.top(),
            Screen::Channel(c) if c.place == Place::Role("flywheel".into())
        )));
    }
}
