//! The role sheet's Machines: its default, the threads with a machine of their own, and where
//! each activation is to run and runs. It only shows; the CLI changes a placement.

use rune::El;
use rune_kit::Kit;

use super::{heading, item};
use crate::client::machines::subject;
use crate::client::roles::Role;

pub(super) fn section(out: El, role: &Role, k: &Kit) -> El {
    let Some(m) = &role.machines else {
        return out;
    };
    let default = m.default_host.as_deref().unwrap_or("unknown");
    out.child(heading("Machines", k))
        .child(item(format!("Default machine {default}"), None, k))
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
