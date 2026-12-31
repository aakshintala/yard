//! A machine's Roles row: whether roles may run there, when it last answered, the hold on role
//! starts with what clears it, and the role activations and helper jobs placed there.

use rune::{El, col, text};
use rune_kit::Kit;

use super::super::home;
use super::{Mark, card_item};
use crate::client::system::Host;

pub(super) fn value(h: &Host, k: &Kit) -> El {
    let quiet = |words: String| text(words).font(k.ty.small).color(k.c.text_muted).wrap();
    let ready = h.role_readiness.as_deref().unwrap_or("readiness unknown");
    let mut out = col().gap(2.0).child(quiet(ready.to_owned()));
    if let Some(at) = h.last_seen {
        out = out.child(quiet(format!("last seen {}", crate::ui::when(at))));
    }
    let hold = &h.role_hold;
    let failed = match hold.failures {
        1 => "1 failed start".to_owned(),
        n => format!("{n} failed starts"),
    };
    if hold.held {
        let mut words = format!("role starts held after {failed}");
        if let Some(remedy) = &hold.remedy {
            words += &format!("; to resume: {remedy}");
        }
        out = out.child(card_item(Mark::Bad, words, k));
    } else if hold.failures > 0 {
        out = out.child(card_item(Mark::Watch, failed, k));
    }
    let members = &h.role_members;
    out.children(members.roles.iter().map(|a| {
        let role = a.role.as_deref().map_or("Role".to_owned(), home::name);
        quiet(format!(
            "{role} A-{} · {}",
            a.activation,
            a.machines.status()
        ))
    }))
    .children(members.helpers.iter().map(|j| {
        let role = j
            .role
            .as_deref()
            .map_or(String::new(), |r| format!(" for {}", home::name(r)));
        quiet(format!(
            "Helper job {}{role} · {}",
            j.job,
            j.machines().status()
        ))
    }))
}
