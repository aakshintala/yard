//! The role sheet's Machines: its default or its list, the threads with a machine of their own, and where
//! each activation is to run and runs, and the control that changes the default (`placement.rs`).

use rune::{El, col};
use rune_kit::{Button, Kit};

use super::{heading, item};
use crate::client::machines::subject;
use crate::client::roles::Role;
use crate::ui::State;
use crate::ui::placement::{self, Choices};

pub(super) fn section(out: El, role: &Role, choices: &Choices, k: &Kit) -> El {
    let Some(m) = &role.machines else {
        return out;
    };
    let default = m.default_host.as_deref().unwrap_or("unknown");
    let new_work = match m.hosts.is_empty() {
        true => format!("Default machine {default}"),
        false => format!("New work: first free of {}", m.hosts.join(", ")),
    };
    // Only the config changes a list.
    let change = (m.hosts.is_empty() && placement::offers(choices)).then(|| {
        let (name, current) = (role.name.clone(), default.to_owned());
        col()
            .px(16.0)
            .pb(8.0)
            .items_start()
            .key("machines-change")
            .child(
                Button::new("Change default")
                    .on_press(move |st: &mut State| placement::open_default(st, &name, &current))
                    .build(k)
                    .key("machines-default"),
            )
    });
    out.child(heading("Machines", k))
        .child(item(new_work, None, k))
        .children(change)
        .children(m.placements.iter().map(|p| {
            item(
                subject(&p.subject),
                Some(format!(
                    "selected machine {} · generation {}",
                    p.host, p.generation
                )),
                k,
            )
        }))
        .children(m.active.iter().map(|a| {
            item(
                format!("A-{} · {}", a.activation, subject(&a.subject)),
                Some(a.machines.full()),
                k,
            )
        }))
}
