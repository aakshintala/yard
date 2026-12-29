//! The Copy button on every code and diff block drawn from Markdown (app.md, Code blocks):
//! the frame [`super::tables`] puts round each block, what a press copies, and the check shown on
//! the pressed block.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::{El, LiveRegion, Tx, row};
use rune_kit::{Kit, Markdown};

use super::post_actions::{self, At};
use super::{State, attach, icons};

/// How long the pressed block shows its check, in seconds.
const SHOWN_SECS: f64 = 2.0;

/// The button's target on the Mac; on the iPhone it is [`icons::TARGET`].
const MAC_TARGET: f32 = 28.0;

/// The library's own code card corner.
const RADIUS: f32 = 6.0;

/// One drawn Markdown document: what tells its blocks from every other's, and where the whole
/// of a block is when the text drawn is cut short.
#[derive(Clone)]
pub(super) struct Doc {
    id: String,
    whole: Whole,
}

#[derive(Clone)]
enum Whole {
    Drawn,
    Text(Rc<str>),
    Read(At),
}

impl Doc {
    pub(super) fn new(id: impl Into<String>) -> Doc {
        Doc {
            id: id.into(),
            whole: Whole::Drawn,
        }
    }

    /// The text drawn is the start of `text`, which is at hand.
    pub(super) fn cut_from(mut self, text: &str) -> Doc {
        self.whole = Whole::Text(text.into());
        self
    }

    /// The text drawn is the start of post `at`, which a press reads first.
    pub(super) fn cut_post(mut self, at: At) -> Doc {
        self.whole = Whole::Read(at);
        self
    }
}

/// A block of a document: its place among the diffs, or among the other fenced and indented
/// blocks.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Block {
    diff: bool,
    index: usize,
}

/// A block that shows the check, until the frame clock reaches `until`.
pub(super) struct Copied {
    doc: String,
    block: Block,
    pub(super) until: f64,
}

thread_local! {
    static COPIED: RefCell<Vec<(String, Block)>> = const { RefCell::new(Vec::new()) };
}

/// Keeps which blocks show the check, for this frame's views, which get no state.
pub(super) fn show(st: &State) {
    let on = st.code_copied.iter().map(|c| (c.doc.clone(), c.block));
    COPIED.set(on.collect());
}

/// `md`, the Markdown of `source`, with the button on each of its code and diff blocks.
pub(super) fn framed(md: Markdown, source: &str, doc: Doc, k: &Kit) -> Markdown {
    let phone = post_actions::phone();
    let on: Vec<Block> = COPIED.with_borrow(|c| {
        let its = c.iter().filter(|(id, _)| *id == doc.id);
        its.map(|(_, block)| *block).collect()
    });
    // All the frame holds beyond the block itself, so that the library may keep its drawing.
    let mut key = DefaultHasher::new();
    (&doc.id, &on, phone, k.dark, k.ty.body.size.to_bits()).hash(&mut key);
    match &doc.whole {
        Whole::Drawn => 0.hash(&mut key),
        Whole::Text(text) => (1, text).hash(&mut key),
        Whole::Read(at) => (2, at.thread, at.post).hash(&mut key),
    }
    let (kit, its, shown) = (k.clone(), doc.clone(), on.clone());
    let md = md
        .code_frame(move |card, f| {
            let block = Block {
                diff: false,
                index: f.index,
            };
            with_button(
                card,
                f.source,
                &its,
                block,
                shown.contains(&block),
                phone,
                &kit,
            )
        })
        .code_frame_key(key.finish());
    // A diff frame stops the library keeping the document, so only one that may hold a diff
    // has it.
    let holds = |word: &str| {
        let mut at = source.as_bytes().windows(word.len());
        at.any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
    };
    if !holds("diff") && !holds("patch") {
        return md;
    }
    let kit = k.clone();
    md.diff_frame(move |card, f| {
        let block = Block {
            diff: true,
            index: f.index,
        };
        with_button(
            card,
            f.source,
            &doc,
            block,
            on.contains(&block),
            phone,
            &kit,
        )
    })
}

/// What a press copies of a block: its source with no line break at its end, so that a pasted
/// command does not run by itself.
fn copied_text(source: &str) -> &str {
    source.trim_end_matches(['\n', '\r'])
}

/// `card` with the button beside its top right corner, where it covers no code and stays put
/// while the code scrolls.
fn with_button(
    card: El,
    source: &str,
    doc: &Doc,
    block: Block,
    copied: bool,
    phone: bool,
    k: &Kit,
) -> El {
    let source = copied_text(source);
    if source.is_empty() {
        return card;
    }
    let (svg, side) = (
        if copied { &icons::CHECK } else { &icons::COPY },
        if phone { icons::TARGET } else { MAC_TARGET },
    );
    let (doc, source) = (doc.clone(), source.to_owned());
    let button = icons::glyph(svg, "Copy code")
        .side(side)
        .on_press(move |st: &mut State, tx: &mut Tx| press(st, &doc, block, &source, tx))
        .build(k)
        .key(format!(
            "copy-{}{}",
            if block.diff { "diff-" } else { "" },
            block.index
        ))
        .keeps_text_selection();
    row()
        .w_full()
        .radius(RADIUS)
        .fill(k.c.layer_01)
        .border(0.5, k.c.border_muted)
        .child(card.grow(1.0).flex_basis(0.0).min_w(0.0))
        .child(button)
}

fn press(st: &mut State, doc: &Doc, block: Block, drawn: &str, tx: &mut Tx) {
    let id = doc.id.clone();
    match &doc.whole {
        Whole::Drawn => copy(st, id, block, drawn.to_owned(), tx),
        Whole::Text(text) => from_whole(st, id, block, text, tx),
        Whole::Read(at) => post_actions::whole_words(st, *at, tx, move |st, _, text, tx| {
            from_whole(st, id, block, &text, tx)
        }),
    }
}

/// Copies `block` as the whole `text` holds it.
fn from_whole(st: &mut State, id: String, block: Block, text: &str, tx: &mut Tx) {
    match super::links::block_source(text, block.diff, block.index) {
        Some(source) => copy(st, id, block, copied_text(&source).to_owned(), tx),
        None => attach::notice(st, "Could not read the whole post", tx),
    }
}

fn copy(st: &mut State, doc: String, block: Block, words: String, tx: &mut Tx) {
    post_actions::copy(st, words, tx);
    let until = st.clock + SHOWN_SECS;
    st.code_copied
        .retain(|c| (c.doc.as_str(), c.block) != (doc.as_str(), block));
    st.code_copied.push(Copied { doc, block, until });
    tx.wake_at(until);
    tx.announce("Copied", LiveRegion::Polite);
}

#[cfg(test)]
mod tests;
