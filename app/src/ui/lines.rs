//! The Mac box's list and quote lines (app.md, The box on the Mac): what the new-line key and
//! Backspace do on an item or a quote line, and which mark typed at a line's start makes it one.
//!
//! Rune's field keeps a line that Shift-Return made as a soft break: a continuation of the line
//! above, drawn with the block's indent and no list mark or quote of its own. So the box never
//! passes Shift to the field in a list or a quote, and a line that becomes an item or a quote is
//! made its own line.

use rune::{Block, Key, KeyEvent, Mods, TextEdit};

/// The block a mark typed at a line's start makes of a line in `current`, `None` when it makes
/// none and the mark stays text. `- `, `* ` and `1. ` start an item, keeping a list's level; `> `
/// starts a quote; three backticks a code block, from a plain line only.
pub fn typed_mark(current: Block, line: &str) -> Option<Block> {
    let typed = match line {
        "- " | "* " => Block::Bullet(0),
        "1. " => Block::Numbered(0),
        "> " => Block::Quote,
        "```" => Block::Code,
        _ => return None,
    };
    match current {
        Block::Paragraph => Some(typed),
        _ if typed.same_kind(current) || typed == Block::Code => None,
        Block::Bullet(l) | Block::Numbered(l) => Some(typed.with_level(l)),
        Block::Quote => Some(typed),
        _ => None,
    }
}

/// Makes the caret's line its own line, not a continuation of the one above, so an item or a
/// quote set on it draws its mark and starts its own item.
pub fn own_line(edit: &mut TextEdit) {
    let line = edit.line_of_byte(edit.range().0) as u32;
    if edit.soft_breaks().contains(&line) {
        let kept = edit.soft_breaks().iter().copied().filter(|&l| l != line);
        edit.set_soft_breaks(kept.collect());
    }
}

/// The new-line key (Shift-Return on the Mac), with the key's own `mods`. On a list item or a
/// quote line it continues the list or quote; on an empty one it ends it, a nested item going
/// out one level first. Elsewhere it is the field's own new line.
pub fn new_line(edit: &mut TextEdit, mods: Mods) {
    let (a, b) = edit.range();
    let block = edit.active_block();
    let marked = edit.selection_in_list() || block == Block::Quote;
    if a == b && marked && edit.line_range(edit.line_of_byte(a)).is_empty() {
        let to = match block.list_level() {
            Some(l) if l > 0 => block.with_level(l - 1),
            _ => Block::Paragraph,
        };
        edit.set_block(to);
        own_line(edit);
        return;
    }
    // The field's Return, with no Shift, makes a new item or quote line of its own.
    let mods = if marked { Mods::default() } else { mods };
    edit.key(
        &KeyEvent {
            key: Key::Enter,
            mods,
        },
        None,
    );
}

/// Backspace with the caret right after an item's or a quote line's mark: removes the mark and
/// keeps the text, a nested item going out one level. False when it is not there, for the field's
/// own Backspace.
pub fn backspace(edit: &mut TextEdit) -> bool {
    let (a, b) = edit.range();
    let line = edit.line_of_byte(a);
    if a != b || edit.line_range(line).start != a || edit.soft_breaks().contains(&(line as u32)) {
        return false;
    }
    let block = edit.active_block();
    let to = match block {
        Block::Bullet(l) | Block::Numbered(l) if l > 0 => block.with_level(l - 1),
        Block::Bullet(_) | Block::Numbered(_) | Block::Quote => Block::Paragraph,
        _ => return false,
    };
    edit.set_block(to);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::rich;

    /// `keys` typed into a new box: `⏎` is the new-line key and `⌫` Backspace, the box's own
    /// handling first as on the Mac, and `←` puts the caret at its line's start; any other
    /// character is typed, and converted as typed.
    fn box_after(keys: &str) -> TextEdit {
        let mut e = rich::rich(TextEdit::default());
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        for c in keys.chars() {
            match c {
                '⏎' => new_line(&mut e, shift),
                '←' => e.set_caret(e.line_range(e.line_of_byte(e.range().0)).start),
                '⌫' if backspace(&mut e) => {}
                _ => {
                    let key = match c {
                        '⌫' => Key::Backspace,
                        _ => Key::Text(c.to_string()),
                    };
                    let before = e.text.clone();
                    e.key(
                        &KeyEvent {
                            key,
                            mods: Mods::default(),
                        },
                        None,
                    );
                    rich::typed(&mut e, &before, &[], None);
                }
            }
        }
        e
    }

    /// Each line's block, and whether it continues the line above.
    fn lines(e: &TextEdit) -> Vec<(Block, bool)> {
        (0..e.blocks().len())
            .map(|l| (e.blocks()[l], e.soft_breaks().contains(&(l as u32))))
            .collect()
    }

    #[test]
    fn a_list_mark_starts_an_item_after_a_blank_line_or_right_under_a_text_line() {
        use Block::{Bullet, Numbered, Paragraph};
        for (keys, md, blocks) in [
            ("1. one", "1. one", vec![Numbered(0)]),
            ("a⏎1. b", "a\n1. b", vec![Paragraph, Numbered(0)]),
            ("a⏎- b", "a\n- b", vec![Paragraph, Bullet(0)]),
            (
                "a⏎⏎1. b",
                "a\n\n1. b",
                vec![Paragraph, Paragraph, Numbered(0)],
            ),
            (
                "a⏎⏎- b⏎c",
                "a\n\n- b\n- c",
                vec![Paragraph, Paragraph, Bullet(0), Bullet(0)],
            ),
        ] {
            let e = box_after(keys);
            assert_eq!(rich::to_markdown(&e), md, "{keys}");
            // Each item is its own line, drawn with its mark, not a continuation of the text.
            let at = lines(&e);
            assert_eq!(at.iter().map(|l| l.0).collect::<Vec<_>>(), blocks, "{keys}");
            for (i, (b, soft)) in at.into_iter().enumerate() {
                assert!(
                    !(b.is_list() && soft),
                    "{keys}: line {i} continues the line above"
                );
            }
            // Sent, it is read as a list: the box reads it back the same.
            assert_eq!(rich::to_markdown(&rich::restore(md, &[], false)), md);
        }
    }

    #[test]
    fn a_list_mark_typed_in_an_item_or_quote_changes_it() {
        for (keys, md) in [
            ("- x⏎1. y", "- x\n1. y"),
            ("1. x⏎- y", "1. x\n- y"),
            ("> q⏎- y", "> q\n- y"),
            ("- x⏎> y", "- x\n> y"),
            // The same mark stays text, and a fence is not read inside an item.
            ("- x⏎- y", "- x\n- \\- y"),
            ("- x⏎```", "- x\n- \\`\\`\\`"),
        ] {
            assert_eq!(rich::to_markdown(&box_after(keys)), md, "{keys}");
        }
    }

    #[test]
    fn the_new_line_key_continues_an_item_or_quote_and_ends_it_on_an_empty_one() {
        use Block::{Bullet, Numbered, Paragraph, Quote};
        for (keys, md, blocks) in [
            ("- a⏎b", "- a\n- b", vec![Bullet(0), Bullet(0)]),
            ("1. a⏎b", "1. a\n2. b", vec![Numbered(0), Numbered(0)]),
            ("> a⏎b", "> a\n> b", vec![Quote, Quote]),
            ("- a⏎⏎b", "- a\n\nb", vec![Bullet(0), Paragraph]),
            ("1. a⏎⏎b", "1. a\n\nb", vec![Numbered(0), Paragraph]),
            ("> a⏎⏎b", "> a\n\nb", vec![Quote, Paragraph]),
        ] {
            let e = box_after(keys);
            assert_eq!(rich::to_markdown(&e), md, "{keys}");
            let want: Vec<_> = blocks.into_iter().map(|b| (b, false)).collect();
            assert_eq!(lines(&e), want, "{keys}");
        }
        // A nested empty item goes out one level, then ends the list.
        let mut e = box_after("- a⏎");
        e.set_block(Block::Bullet(1));
        new_line(&mut e, Mods::default());
        assert_eq!(e.active_block(), Bullet(0));
        new_line(&mut e, Mods::default());
        assert_eq!((e.text.as_str(), e.active_block()), ("a\n", Paragraph));
        // A plain line's new line stays in its paragraph, as before.
        assert_eq!(box_after("a⏎b").soft_breaks(), &[1]);
    }

    #[test]
    fn backspace_right_after_a_mark_removes_the_mark_and_keeps_the_text() {
        use Block::{Bullet, Numbered, Paragraph, Quote};
        for (keys, text, blocks) in [
            ("> a⏎b←⌫", "a\nb", vec![Quote, Paragraph]),
            ("- a⏎b←⌫", "a\nb", vec![Bullet(0), Paragraph]),
            ("1. a⏎b←⌫", "a\nb", vec![Numbered(0), Paragraph]),
            ("> a⏎⌫", "a\n", vec![Quote, Paragraph]),
            ("> a←⌫", "a", vec![Paragraph]),
            // Anywhere else Backspace deletes a character, as it did.
            ("> ab⌫", "a", vec![Quote]),
            ("a⏎b←⌫", "ab", vec![Paragraph]),
        ] {
            let e = box_after(keys);
            assert_eq!(e.text, text, "{keys}");
            assert_eq!(e.blocks(), blocks.as_slice(), "{keys}");
        }
        // A nested item goes out one level first.
        let mut e = box_after("- a⏎b");
        e.set_block(Block::Bullet(1));
        let at = e.line_range(1).start;
        e.set_caret(at);
        assert!(backspace(&mut e));
        assert_eq!(e.blocks(), &[Bullet(0), Bullet(0)]);
    }
}
