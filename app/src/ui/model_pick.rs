//! The model and effort picker of the message box (app.md, The box on the Mac and on iPhone;
//! console-api.md, Model picks): which boxes show it and with what, its control and its menu,
//! and the model's name on a role's post.

use rune::{El, Tx, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Menu, MenuItem, Placement};
use serde::{Deserialize, Serialize};

use super::attach::Target;
use super::{State, channel, thread};
use crate::client::nav::{Direct, Nav};
use crate::client::thread::{Post, Thread};
use crate::client::topics::{NewThread, To};

/// The server's names, in the order the menu lists them.
const MODELS: [&str; 3] = ["haiku", "sonnet", "opus"];
const EFFORTS: [&str; 3] = ["low", "medium", "high"];

/// One of the menu's two groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Group {
    Model,
    Effort,
}

/// A box's picks, as the server names them. `None` is Auto.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct Picked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) effort: Option<String>,
}

impl Picked {
    pub(crate) fn get(&self, group: Group) -> Option<&String> {
        match group {
            Group::Model => self.model.as_ref(),
            Group::Effort => self.effort.as_ref(),
        }
    }

    pub(crate) fn set(&mut self, group: Group, value: Option<String>) {
        match group {
            Group::Model => self.model = value,
            Group::Effort => self.effort = value,
        }
    }
}

/// What a box's menu offers, Auto aside. With neither group the box has no control.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Offer {
    /// The Model group shows, though it may hold Auto alone.
    pub(crate) model_group: bool,
    pub(crate) models: Vec<String>,
    pub(crate) efforts: Vec<String>,
}

impl Offer {
    pub(crate) fn any(&self) -> bool {
        self.model_group || !self.efforts.is_empty()
    }

    /// `picked` without what this box does not offer: what the control shows and a send takes.
    pub(crate) fn fit(&self, picked: &Picked) -> Picked {
        Picked {
            model: picked.model.clone().filter(|m| self.models.contains(m)),
            effort: picked.effort.clone().filter(|e| self.efforts.contains(e)),
        }
    }
}

/// The names of `order` that any of `lists` holds.
fn of<'a>(order: [&str; 3], lists: impl Iterator<Item = &'a Vec<String>> + Clone) -> Vec<String> {
    order
        .into_iter()
        .filter(|name| lists.clone().any(|l| l.iter().any(|n| n == name)))
        .map(str::to_owned)
        .collect()
}

/// What a new-thread or Direct box offers for the message `new`: what any role it would start
/// lists, or any role at all when it names none.
pub(crate) fn offer_new(new: &NewThread, nav: Option<&Nav>) -> Offer {
    let Some(nav) = nav else {
        return Offer::default();
    };
    let mut named: Vec<&str> = new.tags.iter().map(String::as_str).collect();
    match &new.to {
        Some(To::One(role)) => named.push(role),
        Some(To::Many(roles)) => named.extend(roles.iter().map(String::as_str)),
        None => {}
    }
    let every = named.is_empty() || named.contains(&super::compose::ALL);
    let roles: Vec<&Direct> = nav
        .direct
        .iter()
        .filter(|d| every || named.contains(&d.role.as_str()))
        .collect();
    let models = of(MODELS, roles.iter().map(|d| &d.models));
    Offer {
        model_group: !models.is_empty(),
        models,
        efforts: of(EFFORTS, roles.iter().map(|d| &d.efforts)),
    }
}

/// What an open thread's box offers: a group for each pick the thread has, with the models of
/// the role the thread is with.
pub(crate) fn offer_thread(t: &Thread, nav: Option<&Nav>) -> Offer {
    let row = |role: &String| {
        nav?.direct
            .iter()
            .find(|d| &d.role == role && !d.models.is_empty())
    };
    let role = t
        .direct_role
        .iter()
        .chain(&t.to)
        .chain(&t.members)
        .find_map(row);
    let mut offer = Offer::default();
    if let Some(pick) = &t.model_pick {
        // What the role lists, and the thread's own pick: the role may have no entry for it.
        let mut names = role.map(|d| d.models.clone()).unwrap_or_default();
        names.push(pick.clone());
        offer.model_group = true;
        offer.models = of(MODELS, std::iter::once(&names));
    }
    if t.effort_pick.is_some() {
        offer.efforts = EFFORTS.map(str::to_owned).to_vec();
    }
    offer
}

/// The name of the model that wrote `p`, for a post by a role that lists models.
pub(crate) fn written_by<'a>(p: &'a Post, nav: Option<&Nav>) -> Option<&'a str> {
    by_role(p.model.as_deref(), &p.sender, nav)
}

pub(crate) fn by_role<'a>(
    model: Option<&'a str>,
    sender: &str,
    nav: Option<&Nav>,
) -> Option<&'a str> {
    model.filter(|_| {
        nav.is_some_and(|n| {
            n.direct
                .iter()
                .any(|d| d.role == sender && !d.models.is_empty())
        })
    })
}

/// A pick's name as the box shows it.
fn name(value: Option<&String>) -> String {
    let value = value.map_or("auto", String::as_str);
    let mut chars = value.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What the control reads, and its accessible label.
pub(crate) fn words(offer: &Offer, picked: &Picked) -> (String, String) {
    let model = name(picked.model.as_ref());
    let effort = name(picked.effort.as_ref());
    let shown = match picked.effort {
        Some(_) => format!("{model}, {effort}"),
        None => model.clone(),
    };
    let label = match offer.efforts.is_empty() {
        true => format!("Model: {model}"),
        false => format!("Model: {model}, effort: {effort}"),
    };
    (shown, label)
}

/// The open menu: whose box, and what it offered and ticked when it was opened.
#[derive(Debug, Clone)]
pub(crate) struct Open {
    pub(crate) to: Target,
    offer: Offer,
    picked: Picked,
}

/// The keys of the control and of its menu, for each box.
fn keys(to: Target) -> (&'static str, &'static str) {
    match to {
        Target::Reply(_) => ("reply-model", "reply-model-menu"),
        Target::NewThread => ("compose-model", "compose-model-menu"),
        Target::Ticket(_) => ("ticket-comment-model", "ticket-comment-model-menu"),
    }
}

/// The control just before Send: the picks in a small text button that opens the menu. `None`
/// when the box offers nothing.
pub(crate) fn control(
    to: Target,
    offer: Offer,
    picked: &Picked,
    open: bool,
    sending: bool,
    phone: bool,
    k: &Kit,
) -> Option<El> {
    if matches!(to, Target::Ticket(_)) || !offer.any() {
        return None;
    }
    let picked = offer.fit(picked);
    let (shown, label) = words(&offer, &picked);
    let (key, menu) = keys(to);
    let mut button = Button::new(label)
        .variant(ButtonVariant::Ghost)
        .disabled(sending)
        .on_press(move |st: &mut State| {
            st.picking = Some(Open {
                to,
                offer: offer.clone(),
                picked: picked.clone(),
            })
        })
        .label_with(move |font, ink| {
            row()
                .gap(2.0)
                .center_y()
                .child(text(shown).font(font).color(ink))
                .child(super::icons::mark(&super::icons::DOWN, 14.0, ink))
        })
        .build(k)
        .key(key);
    if phone {
        let target = super::phone_box::TARGET;
        button = button.min_h(target).min_w(target);
    }
    Some(Menu::new(menu).trigger(button).open(open).build_trigger(k))
}

/// The menu, over everything, while open: the models, then the efforts, the current one of
/// each ticked.
pub(crate) fn menu(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let Some(open) = &st.picking else {
        return;
    };
    let to = open.to;
    let mut menu = Menu::new(keys(to).1)
        .open(true)
        .placement(Placement::TopStart)
        .on_close(|st: &mut State| st.picking = None);
    let offer = &open.offer;
    let groups = [
        (
            Group::Model,
            "Model",
            "model",
            offer.model_group,
            &offer.models,
        ),
        (
            Group::Effort,
            "Effort",
            "effort",
            !offer.efforts.is_empty(),
            &offer.efforts,
        ),
    ];
    let mut first = true;
    for (group, title, slug, shown, values) in groups {
        if !shown {
            continue;
        }
        if !first {
            menu = menu.separator();
        }
        first = false;
        menu = menu.group_label(title);
        for value in std::iter::once(None).chain(values.iter().map(Some)) {
            let current = open.picked.get(group) == value;
            let shown = name(value);
            let key = format!("{slug}-{}", shown.to_lowercase());
            let value = value.cloned();
            menu = menu.item(MenuItem::new(shown).key(key).checked(current).on_select_tx(
                move |st: &mut State, _: &mut Tx| {
                    st.picking = None;
                    match to {
                        Target::Reply(id) => thread::pick(st, id, group, value.clone()),
                        Target::NewThread => channel::set_pick(st, group, value.clone()),
                        Target::Ticket(_) => {}
                    }
                },
            ));
        }
    }
    menu.build_overlay(k, layer);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};
    use serde_json::{Value, json};

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::channel::tests::opened as channel_opened;
    use crate::ui::compose::Draft;
    use crate::ui::thread::tests::opened;
    use crate::ui_tests::{KEPT, MAC, PHONE, compare, has, press, tap, texts, until};

    /// The fixture nav with `models` and `efforts` on every role; `None` leaves the field out,
    /// as an older server does.
    fn nav(models: Option<Value>, efforts: Option<Value>) -> String {
        let mut nav: Value =
            serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
        for row in nav["direct"].as_array_mut().unwrap() {
            let row = row.as_object_mut().unwrap();
            row.remove("models");
            row.remove("efforts");
            if let Some(models) = &models {
                row.insert("models".into(), models.clone());
            }
            if let Some(efforts) = &efforts {
                row.insert("efforts".into(), efforts.clone());
            }
        }
        nav.to_string()
    }

    fn full() -> String {
        nav(
            Some(json!(["haiku", "sonnet", "opus"])),
            Some(json!(["low", "medium", "high"])),
        )
    }

    /// Thread 10 as the coordinator's, with these picks and a reply by each of two models.
    fn thread(model: Value, effort: Value) -> String {
        let mut t: Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                .unwrap();
        t["to"] = json!("coordinator");
        t["model_pick"] = model;
        t["effort_pick"] = effort;
        let first = t["posts"][0].clone();
        let by = [json!("Sonnet"), json!("Opus"), json!("Opus"), Value::Null];
        let posts: Vec<Value> = (1..)
            .zip(by)
            .map(|(n, model)| {
                let mut p = first.clone();
                p["id"] = json!(9000 + n);
                p["sender"] = json!("coordinator");
                p["text"] = json!(format!("Reply {n}"));
                p["model"] = model;
                p
            })
            .collect();
        t["posts"] = json!(posts);
        t.to_string()
    }

    fn label(rt: &Runtime<State>, key: &str) -> String {
        crate::ui_tests::element(rt, key)
            .and_then(|e| e.label)
            .unwrap_or_default()
    }

    fn choose(rt: &mut Runtime<State>, control: &str, item: &str) {
        tap(rt, control);
        rt.frame(1.0 / 60.0);
        tap(rt, item);
        rt.frame(1.0 / 60.0);
    }

    /// Draws frames until `key` is labelled `want`: an answer lands when its task does.
    fn shows(rt: &mut Runtime<State>, key: &str, want: &str) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while label(rt, key) != want {
            assert!(std::time::Instant::now() < end, "{}", label(rt, key));
            std::thread::sleep(std::time::Duration::from_millis(5));
            rt.frame(1.0 / 60.0);
        }
    }

    fn model_writes(fake: &Fake) -> Vec<Value> {
        fake.written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with("/api/topics/10/model"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect()
    }

    #[test]
    fn a_new_box_offers_what_the_roles_it_would_start_list() {
        let mut listed: Value =
            serde_json::from_str(&nav(Some(json!([])), Some(json!([])))).unwrap();
        listed["direct"][0]["models"] = json!(["opus", "haiku"]);
        listed["direct"][0]["efforts"] = json!(["high"]);
        let nav: Nav = serde_json::from_value(listed).unwrap();
        let with = nav.direct[0].role.clone();
        let without = nav.direct[1].role.clone();
        let offer = |to: Option<&str>| {
            let new = NewThread {
                to: to.map(|r| To::One(r.into())),
                ..NewThread::default()
            };
            offer_new(&new, Some(&nav))
        };
        let listed = Offer {
            model_group: true,
            models: vec!["haiku".into(), "opus".into()],
            efforts: vec!["high".into()],
        };
        assert_eq!(offer(Some(&with)), listed);
        assert_eq!(offer(None), listed, "no role named: any role's lists");
        assert!(!offer(Some(&without)).any());
    }

    #[test]
    fn the_control_reads_the_model_then_an_effort_that_is_not_auto() {
        let offer = Offer {
            model_group: true,
            models: vec!["opus".into()],
            efforts: vec!["high".into()],
        };
        for (model, effort, shown, label) in [
            (None, None, "Auto", "Model: Auto, effort: Auto"),
            (Some("opus"), None, "Opus", "Model: Opus, effort: Auto"),
            (
                None,
                Some("high"),
                "Auto, High",
                "Model: Auto, effort: High",
            ),
            (
                Some("opus"),
                Some("high"),
                "Opus, High",
                "Model: Opus, effort: High",
            ),
        ] {
            let picked = Picked {
                model: model.map(str::to_owned),
                effort: effort.map(str::to_owned),
            };
            assert_eq!(words(&offer, &picked), (shown.into(), label.into()));
        }
    }

    #[test]
    fn a_kept_draft_keeps_its_picks() {
        let mut draft = Draft::new();
        draft.picked = Picked {
            model: Some("opus".into()),
            effort: Some("high".into()),
        };
        let kept = serde_json::to_string(&draft.saved()).unwrap();
        let back = Draft::restored(serde_json::from_str(&kept).unwrap());
        assert_eq!(back.picked, draft.picked);
    }

    #[test]
    fn a_reply_names_its_model_and_a_pick_is_written_at_once() {
        for size in [MAC, PHONE] {
            let fake = Arc::new(Fake::console());
            fake.serve("/api/nav", full());
            fake.serve("/api/topics/10", thread(json!("auto"), json!("auto")));
            let mut rt = opened(&fake, size, 10);
            let shown = texts(&rt);
            assert!(shown.iter().any(|t| t == "· Sonnet"), "{shown:?}");
            assert!(shown.iter().any(|t| t == "· Opus"), "{shown:?}");
            assert_eq!(shown.iter().filter(|t| t.starts_with("· ")).count(), 3);
            if size == PHONE {
                assert!(!has(&rt, "reply-model"), "not on the unfocused capsule");
                tap(&mut rt, "reply");
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(label(&rt, "reply-model"), "Model: Auto, effort: Auto");
            fake.after_write(
                "POST /api/topics/10/model",
                "/api/topics/10",
                thread(json!("opus"), json!("auto")),
            );
            choose(&mut rt, "reply-model", "model-opus");
            until(&mut rt, |st| st.picks_out.is_empty());
            rt.frame(1.0 / 60.0);
            assert_eq!(model_writes(&fake), [json!({"model": "opus"})]);
            assert_eq!(label(&rt, "reply-model"), "Model: Opus, effort: Auto");

            // With no read to say so, the answered write alone keeps the effort.
            fake.fail_reads("/api/topics/10", Some(500));
            fake.after_write(
                "POST /api/topics/10/model",
                "/api/topics/10",
                thread(json!("opus"), json!("high")),
            );
            choose(&mut rt, "reply-model", "effort-high");
            until(&mut rt, |st| st.picks_out.is_empty());
            rt.frame(1.0 / 60.0);
            assert_eq!(model_writes(&fake)[1], json!({"effort": "high"}));
            assert_eq!(label(&rt, "reply-model"), "Model: Opus, effort: High");
            fake.fail_reads("/api/topics/10", None);

            for (item, sent, why) in [
                ("effort-low", json!({"effort": "low"}), "no such effort"),
                ("model-haiku", json!({"model": "haiku"}), "no such model"),
            ] {
                fake.answer_writes(400, &format!(r#"{{"ok":false,"error":"{why}"}}"#));
                choose(&mut rt, "reply-model", item);
                until(&mut rt, |st| st.picks_out.is_empty());
                rt.frame(1.0 / 60.0);
                assert_eq!(model_writes(&fake).last(), Some(&sent));
                assert_eq!(label(&rt, "reply-model"), "Model: Opus, effort: High");
                assert!(texts(&rt).iter().any(|t| t.contains(why)));
            }
        }
    }

    #[test]
    fn a_thread_offers_its_roles_list_and_its_own_pick_and_invents_no_other() {
        let offered = |listed: Value, pick: &str| {
            let nav: Nav = serde_json::from_str(&nav(Some(listed), None)).unwrap();
            let t: Thread = serde_json::from_str(&thread(json!(pick), Value::Null)).unwrap();
            let offer = offer_thread(&t, Some(&nav));
            assert!(offer.any(), "a thread with a pick keeps its control");
            offer.models
        };
        assert_eq!(
            offered(json!(["haiku", "opus"]), "sonnet"),
            ["haiku", "sonnet", "opus"]
        );
        assert_eq!(offered(json!(["opus"]), "auto"), ["opus"]);
        assert_eq!(offered(json!([]), "sonnet"), ["sonnet"]);
        assert!(offered(json!([]), "auto").is_empty(), "Auto alone");
    }

    #[test]
    fn a_second_pick_waits_for_the_first_write_and_is_the_one_kept() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/nav", full());
        fake.serve("/api/topics/10", thread(json!("auto"), json!("auto")));
        let mut rt = opened(&fake, MAC, 10);
        fake.answer_writes(400, r#"{"ok":false,"error":"not that one"}"#);
        fake.hold_writes();
        choose(&mut rt, "reply-model", "model-haiku");
        assert!(fake.wait_for_handled("/10/model", std::time::Duration::from_secs(10)));
        fake.answer_writes(200, r#"{"ok":true}"#);
        fake.after_write(
            "POST /api/topics/10/model",
            "/api/topics/10",
            thread(json!("opus"), json!("auto")),
        );
        choose(&mut rt, "reply-model", "model-opus");
        // A pick starts its write as it is made, or waits: this one has started none.
        rt.update(|st, _| assert_eq!(st.pick_writes, 1));
        fake.release_writes();
        until(&mut rt, |st| st.picks_out.is_empty());
        rt.frame(1.0 / 60.0);
        assert_eq!(
            model_writes(&fake),
            [json!({"model": "haiku"}), json!({"model": "opus"})]
        );
        assert_eq!(label(&rt, "reply-model"), "Model: Opus, effort: Auto");
        assert!(!texts(&rt).iter().any(|t| t.contains("not that one")));
    }

    #[test]
    fn a_read_made_before_an_answered_pick_does_not_put_the_older_one_back() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/nav", full());
        fake.serve("/api/topics/10", thread(json!("auto"), json!("auto")));
        let mut rt = opened(&fake, MAC, 10);
        let reads = |fake: &Fake| {
            let asked = fake.asked();
            asked
                .iter()
                .filter(|u| u.ends_with("/api/topics/10"))
                .count()
        };
        let before = reads(&fake);
        fake.hold_next_read("/api/topics/10", thread(json!("auto"), json!("auto")));
        rt.update(|st, _| crate::ui::thread::refresh(st, 10));
        let watch = Arc::clone(&fake);
        until(&mut rt, move |_| reads(&watch) > before);
        // The first pick is stored, and the one made while it was out is refused.
        fake.after_write(
            "POST /api/topics/10/model",
            "/api/topics/10",
            thread(json!("haiku"), json!("auto")),
        );
        fake.hold_writes();
        choose(&mut rt, "reply-model", "model-haiku");
        assert!(fake.wait_for_handled("/10/model", std::time::Duration::from_secs(10)));
        fake.answer_writes(400, r#"{"ok":false,"error":"not that one"}"#);
        choose(&mut rt, "reply-model", "model-opus");
        fake.release_writes();
        until(&mut rt, |st| st.picks_out.is_empty());
        let mut ran = 0;
        rt.update(|st, _| ran = st.ran);
        fake.release_next_read();
        until(&mut rt, move |st| st.ran > ran);
        rt.frame(1.0 / 60.0);
        assert_eq!(label(&rt, "reply-model"), "Model: Haiku, effort: Auto");
    }

    #[test]
    fn an_older_server_shows_neither_picker_nor_names_and_no_effort_means_models_alone() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/nav", nav(None, None));
        let rt = opened(&fake, MAC, 10);
        assert!(!has(&rt, "reply-model"));
        assert!(!texts(&rt).iter().any(|t| t.starts_with("· ")));

        let fake = Arc::new(Fake::console());
        fake.serve("/api/nav", nav(Some(json!(["opus"])), None));
        fake.serve("/api/topics/10", thread(json!("auto"), Value::Null));
        let mut rt = opened(&fake, MAC, 10);
        assert_eq!(label(&rt, "reply-model"), "Model: Auto");
        tap(&mut rt, "reply-model");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "model-opus") && !has(&rt, "effort-high"));
    }

    #[test]
    fn a_new_thread_and_a_direct_message_send_the_picks_then_go_back_to_auto() {
        for row in ["channel-identities", "role-coordinator"] {
            let fake = Arc::new(Fake::console());
            fake.serve("/api/nav", full());
            let mut rt = channel_opened(&fake, MAC, row);
            tap(&mut rt, "compose-text");
            press(&mut rt, Key::Text("x".into()));
            choose(&mut rt, "compose-model", "model-sonnet");
            choose(&mut rt, "compose-model", "effort-low");
            assert_eq!(
                label(&rt, "compose-model"),
                "Model: Sonnet, effort: Low",
                "{row}"
            );
            tap(&mut rt, "compose-send");
            let url = format!("{KEPT}/api/topics");
            shows(&mut rt, "compose-model", "Model: Auto, effort: Auto");
            let body: Value = fake
                .written()
                .into_iter()
                .find(|(_, u, _)| *u == url)
                .map(|(_, _, b)| serde_json::from_slice(&b).unwrap())
                .unwrap();
            assert_eq!(body["model"], "sonnet", "{row}");
            assert_eq!(body["effort"], "low", "{row}");
        }
    }

    /// The kept drawing, and with `SCREENSHOTS` set a picture at iPhone's largest text size too.
    fn drawn(rt: &mut Runtime<State>, name: &str, phone: bool) {
        compare(rt, name);
        let Some(dir) = crate::shots::dir() else {
            return;
        };
        if phone {
            rt.set_system_text_scale(crate::access_tests::SIZES[2]);
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            crate::shots::write(rt, &dir, &format!("{name}-largest"));
            rt.set_system_text_scale(1.0);
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
        }
    }

    #[test]
    fn the_box_its_menu_and_the_replies_names_are_drawn_light_and_dark() {
        for (size, on) in [(MAC, "mac"), (PHONE, "phone")] {
            for (dark, shade) in [(false, ""), (true, "-dark")] {
                let fake = Arc::new(Fake::console());
                fake.serve("/api/nav", full());
                fake.serve("/api/topics/10", thread(json!("opus"), json!("high")));
                let mut rt = opened(&fake, size, 10);
                rt.set_system_dark(dark);
                if size == PHONE {
                    tap(&mut rt, "reply");
                }
                rt.frame(1.0 / 60.0);
                let phone = size == PHONE;
                drawn(&mut rt, &format!("model-pick-{on}{shade}"), phone);
                tap(&mut rt, "reply-model");
                rt.frame(1.0 / 60.0);
                drawn(&mut rt, &format!("model-pick-menu-{on}{shade}"), phone);
            }
        }
    }
}
