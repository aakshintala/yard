//! Search's "Channels and roles" group (app.md, Search in the app; console-api.md, Search): the
//! channels and roles whose names hold the words, matched against the nav Home read, so they show
//! as the owner types and with no read of the console.

use std::cmp::Reverse;

use rune::{El, col, el, text};
use rune_kit::Kit;

use super::{SHORTEST, Search, find, small};
use crate::client::nav::{Mark, Nav};
use crate::client::topics;
use crate::ui::{Fit as _, State, channel, home, links, mark, thread};

/// The Kind chip's value for the group alone: the console is not searched.
pub(super) const KIND: &str = "place";
/// The key of the row that shows every match.
const ALL: &str = "named-all";
/// The matches shown before that row.
const FIRST: usize = 5;

/// A channel or a role whose name holds the words.
#[derive(Clone, PartialEq)]
pub(crate) struct Named {
    pub(super) place: channel::Place,
    name: String,
    face: Face,
    hidden: bool,
}

/// What stands before the name, as on Home.
/// A channel's mark, equal to another by its icon's name.
#[derive(Clone, Copy)]
struct Drawn(&'static rune::Icon);

impl PartialEq for Drawn {
    fn eq(&self, other: &Self) -> bool {
        self.0.name == other.0.name
    }
}

#[derive(Clone, PartialEq)]
enum Face {
    Sign(Drawn),
    /// A role's mark, and its picture's hash.
    Mark(Option<Mark>, Option<String>),
}

impl Named {
    pub(super) fn key(&self) -> String {
        match &self.place {
            channel::Place::Channel(topics::Channel::General, _) => "named-general".into(),
            channel::Place::Channel(topics::Channel::Work(slug), _) => {
                format!("named-channel-{slug}")
            }
            channel::Place::Role(role) => format!("named-role-{role}"),
        }
    }
}

/// `s` as names are compared: in lowercase, with no accents.
fn plain(s: &str) -> String {
    let mut parts = String::new();
    rune_unicode::decompose_nfd(&s.to_lowercase(), &mut parts);
    let mut out = String::with_capacity(parts.len());
    for c in parts.chars() {
        match c {
            // Accents, and the other marks written over or under a letter, such as Arabic's
            // vowel marks. Left in, they would also cut a name into words.
            c if rune_unicode::lookup(c).general_category().is_mark() => {}
            // Letters that do not come apart.
            'ł' => out.push('l'),
            'ø' => out.push('o'),
            'đ' | 'ð' => out.push('d'),
            'ħ' => out.push('h'),
            'ŧ' => out.push('t'),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'þ' => out.push_str("th"),
            _ => out.push(c),
        }
    }
    out
}

/// The places `nav` holds that `typed` finds: every word of it starts a word of one of the
/// place's names. A place whose shown name is `typed` comes first, not one whose slug or id
/// is, then the rest by latest activity.
fn matches(nav: &Nav, typed: &str) -> Vec<Named> {
    let whole = plain(typed);
    let words = thread::words(&whole);
    if words.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(bool, Option<i64>, Named)> = Vec::new();
    let mut add = |names: &[&str], last_at: Option<i64>, named: Named| {
        let names: Vec<String> = names.iter().map(|n| plain(n)).collect();
        let holds = names.iter().any(|name| {
            let held = thread::words(name);
            words.iter().all(|w| held.iter().any(|h| h.starts_with(w)))
        });
        if holds {
            found.push((plain(&named.name) == whole, last_at, named));
        }
    };
    add(
        &["General"],
        nav.general.last_at,
        Named {
            place: channel::Place::Channel(topics::Channel::General, "General".into()),
            name: "General".into(),
            face: Face::Sign(Drawn(&crate::ui::icons::HASH)),
            hidden: false,
        },
    );
    for w in &nav.works {
        add(
            &[&w.name, &w.slug],
            w.last_at,
            Named {
                place: channel::Place::Channel(
                    topics::Channel::Work(w.slug.clone()),
                    w.name.clone(),
                ),
                name: w.name.clone(),
                face: Face::Sign(Drawn(home::channel_sign())),
                hidden: w.hidden,
            },
        );
    }
    let display = nav.display_names();
    for role in Search::roles(nav) {
        let name = display
            .get(role)
            .cloned()
            .unwrap_or_else(|| home::id_name(role));
        let last_at = nav
            .direct
            .iter()
            .find(|d| d.role == role)
            .and_then(|d| d.last_at);
        add(
            &[&name, role],
            last_at,
            Named {
                place: channel::Place::Role(role.to_owned()),
                name: name.clone(),
                face: Face::Mark(
                    nav.mark(role).cloned(),
                    nav.picture(role).map(str::to_owned),
                ),
                hidden: false,
            },
        );
    }
    // Stable: a tie keeps the nav's order.
    found.sort_by_key(|(exact, last_at, _)| (!exact, Reverse(*last_at)));
    found.into_iter().map(|(.., named)| named).collect()
}

/// Matches the names again, each frame: the words change as they are typed, and the nav lands
/// and changes under the screen. Returns whether the matches changed.
pub(super) fn refresh(st: &mut State) -> bool {
    let Some(typed) = find(st).map(|s| s.edit.text.trim().to_owned()) else {
        return false;
    };
    let found = home::nav_now(st)
        .filter(|_| typed.len() >= SHORTEST)
        .map(|nav| matches(nav, &typed));
    let Some(s) = find(st).filter(|s| s.found != found) else {
        return false;
    };
    s.keeping(|s| s.found = found);
    true
}

impl Search {
    /// Every match, when the chips let the group show; `None` when they do not, and before
    /// Home's read is in. In, set by the screen Search was opened from, does not hide it until
    /// the owner has made a choice in In or From.
    pub(super) fn named(&self) -> Option<&[Named]> {
        let shows = match self.kind.as_ref().map(|(v, _)| v.as_str()) {
            Some(KIND) => true,
            None => !self.chose_scope || (self.place.is_none() && self.from.is_none()),
            Some(_) => false,
        };
        self.found.as_deref().filter(|_| shows)
    }

    /// The group's rows, and the count "Show all" names when there are more than they are.
    pub(super) fn group(&self) -> (&[Named], Option<usize>) {
        let all = self.named().unwrap_or_default();
        if all.len() > FIRST && !self.all_named && !self.places_alone() {
            (&all[..FIRST], Some(all.len()))
        } else {
            (all, None)
        }
    }

    /// The keys of the group's rows as Up and Down walk them.
    pub(super) fn group_keys(&self) -> Vec<String> {
        let (named, more) = self.group();
        let mut out: Vec<String> = named.iter().map(Named::key).collect();
        out.extend(more.map(|_| ALL.to_owned()));
        out
    }
}

/// Opens a channel, or the conversation with a role. A hidden channel stays hidden.
pub(super) fn open(st: &mut State, place: channel::Place) {
    links::open_place(st, place);
}

/// "Show all": the rest of the matches, where they are.
pub(super) fn show_all(st: &mut State) {
    if let Some(s) = find(st) {
        s.keeping(|s| s.all_named = true);
    }
}

fn row(named: &Named, selected: bool, k: &Kit) -> El {
    let label = match named.hidden {
        true => format!("{}, Hidden", named.name),
        false => named.name.clone(),
    };
    let face = match (&named.face, &named.place) {
        (Face::Mark(held, picture), channel::Place::Role(role)) => {
            mark::view(held.as_ref(), picture.as_deref(), role, 22.0, false, k)
        }
        (Face::Sign(Drawn(sign)), _) => home::sign_column(sign, k.text_size(22.0), k),
        (Face::Mark(..), _) => el(),
    };
    let place = named.place.clone();
    let mut out = home::press_row(named.key(), label, move |st| open(st, place.clone()))
        .focusable(true)
        .child(face)
        .child(
            text(named.name.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .grow(1.0)
                .min_w(0.0)
                .fit(k),
        );
    if named.hidden {
        out = out.child(small("Hidden".into(), k));
    }
    if selected {
        out = out.fill(k.c.bg_deep);
    }
    out
}

/// The group under its heading, when it has a row.
pub(super) fn view(s: &Search, k: &Kit) -> Option<El> {
    let (named, more) = s.group();
    if named.is_empty() {
        return None;
    }
    let mut out = col()
        .w_full()
        .child(home::heading("Channels and roles", k).key("search-named-head"));
    for (i, n) in named.iter().enumerate() {
        out = out.child(row(n, s.sel == Some(i), k));
    }
    if let Some(total) = more {
        let words = format!("Show all {total}");
        let mut all = home::press_row(ALL.into(), words.clone(), show_all)
            .focusable(true)
            .child(
                text(words)
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .fit(k),
            );
        if s.sel == Some(named.len()) {
            all = all.fill(k.c.bg_deep);
        }
        out = out.child(all);
    }
    Some(out)
}

#[cfg(test)]
mod tests;
