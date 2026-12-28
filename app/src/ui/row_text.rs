//! A post's Markdown as the one run of text an Inbox or Recent row shows (app.md, Inbox rows).
//! Headings, paragraphs, list items, quotes, table cells and code blocks are joined with one
//! space, and so are line breaks and runs of whitespace: no bullets, bars or blank lines. Bold,
//! italic, strikethrough and inline code are kept as spans, a heading is bold, and a link is its
//! label in the link colour. No marker shows: a marker that opened and was cut off drops out and
//! its style runs to the end, while a lone `*` or `_` that opens nothing stays. Text that comes out
//! empty (an image alone, a rule) falls back to the original text with whitespace collapsed.
//!
//! [`line`] is the pure part, tested without a window; [`Line::spans`] and [`Line::strikes`] give
//! the element its styling. The row chooses the base colour and weight.

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use rune::{Color, Span};

/// The inline style of one run of a row's text. Each flag is a style a span can carry; a link is
/// drawn in the link colour, and its label is not pressable apart from the row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
}

/// The text of one row line and the styled runs of it, by byte range.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    runs: Vec<(Range<usize>, Style)>,
}

/// The styles currently open in the source, by how many of each are open.
#[derive(Default)]
struct Open {
    bold: u32,
    italic: u32,
    strike: u32,
    link: u32,
    heading: u32,
    image: u32,
}

impl Open {
    /// The style of a piece of text under the open tags and the markers that were cut off.
    fn style(&self, cut: Style, code: bool) -> Style {
        Style {
            bold: self.bold > 0 || self.heading > 0 || cut.bold,
            italic: self.italic > 0 || cut.italic,
            strike: self.strike > 0 || cut.strike,
            code: code || cut.code,
            link: self.link > 0,
        }
    }
}

/// Turns `markdown` into a row's line. See the module header for what is kept and dropped.
pub fn line(markdown: &str) -> Line {
    let mut out = Line::default();
    let mut open = Open::default();
    let mut cut = Style::default();
    // The source byte where the marker run last cut off ends: the markers in it are dropped.
    let mut cut_end = 0usize;
    let mut space = false;
    let parser = Parser::new_ext(
        markdown,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES,
    );
    for (event, src) in parser.into_offset_iter() {
        match event {
            Event::Start(tag) => match tag {
                Tag::Strong => open.bold += 1,
                Tag::Emphasis => open.italic += 1,
                Tag::Strikethrough => open.strike += 1,
                Tag::Link { .. } => open.link += 1,
                Tag::Image { .. } => open.image += 1,
                Tag::Heading { .. } => {
                    open.heading += 1;
                    space = true;
                }
                _ => space = true,
            },
            Event::End(end) => match end {
                TagEnd::Strong => open.bold = open.bold.saturating_sub(1),
                TagEnd::Emphasis => open.italic = open.italic.saturating_sub(1),
                TagEnd::Strikethrough => open.strike = open.strike.saturating_sub(1),
                TagEnd::Link => open.link = open.link.saturating_sub(1),
                TagEnd::Image => open.image = open.image.saturating_sub(1),
                TagEnd::Heading(_) => {
                    open.heading = open.heading.saturating_sub(1);
                    space = true;
                }
                _ => space = true,
            },
            // An image's alt text is not running text: an image alone leaves nothing.
            Event::Text(s) if open.image == 0 => {
                let opened = opener(markdown, src.start).filter(|_| src.start >= cut_end);
                if let Some((len, style)) = opened {
                    cut.bold |= style.bold;
                    cut.italic |= style.italic;
                    cut.strike |= style.strike;
                    cut.code |= style.code;
                    cut_end = src.start + len;
                }
                // pulldown-cmark may give a cut-off run one character to an event; the rest of
                // the run, inside `cut_end`, is dropped here too.
                let text: &str = &s;
                let mark = markdown.as_bytes().get(src.start).copied().unwrap_or(0);
                let inside = cut_end.saturating_sub(src.start);
                let n = text.bytes().take(inside).take_while(|b| *b == mark).count();
                let style = open.style(cut, false);
                push(&mut out, &mut space, &text[n..], style);
            }
            Event::Code(s) if open.image == 0 => {
                let style = open.style(cut, true);
                push(&mut out, &mut space, &s, style);
            }
            Event::SoftBreak | Event::HardBreak | Event::Rule => space = true,
            // Raw HTML is not text a row can show; the text between its tags still is.
            _ => {}
        }
    }
    if out.text.is_empty() {
        out.text = markdown.split_whitespace().collect::<Vec<_>>().join(" ");
        out.runs.clear();
    }
    out
}

impl Line {
    /// The styled runs as text and style, for the tests of [`line`].
    #[cfg(test)]
    pub fn styled(&self) -> Vec<(&str, Style)> {
        self.runs
            .iter()
            .filter(|(_, s)| *s != Style::default())
            .map(|(r, s)| (&self.text[r.clone()], *s))
            .collect()
    }

    /// The spans that draw the styles: bold at weight 700, italic, inline code in the monospace
    /// face and a link in `link`. Strikethrough is [`Line::strikes`], as an element's line.
    pub fn spans(&self, link: Color) -> Vec<Span> {
        self.runs
            .iter()
            .filter(|(_, s)| *s != Style::default())
            .map(|(r, s)| {
                let mut span = Span::new(r.start, r.end);
                if s.bold {
                    span = span.weight(700.0);
                }
                span.italic = s.italic;
                span.mono = s.code;
                if s.link {
                    span.color = Some(link);
                }
                span
            })
            .collect()
    }

    /// The strikethrough lines of the struck runs, by byte range, drawn in the text's colour.
    pub fn strikes(&self) -> Vec<(usize, usize, Option<Color>)> {
        self.runs
            .iter()
            .filter(|(_, s)| s.strike)
            .map(|(r, _)| (r.start, r.end, None))
            .collect()
    }
}

/// Appends `s` to `out`, collapsing whitespace into one space. The space takes the style on both
/// of its sides when they agree, and is plain where a style starts or ends, so a span never
/// begins or ends on a space. A space is never at the start of the line.
fn push(out: &mut Line, space: &mut bool, s: &str, style: Style) {
    for c in s.chars() {
        if c.is_whitespace() {
            *space = true;
            continue;
        }
        if std::mem::take(space) && !out.text.is_empty() {
            let before = out.runs.last().map(|(_, s)| *s);
            let joined = if before == Some(style) {
                style
            } else {
                Style::default()
            };
            emit(out, ' ', joined);
        }
        emit(out, c, style);
    }
}

fn emit(out: &mut Line, c: char, style: Style) {
    let start = out.text.len();
    out.text.push(c);
    let end = out.text.len();
    match out.runs.last_mut() {
        Some((r, s)) if r.end == start && *s == style => r.end = end,
        _ => out.runs.push((start..end, style)),
    }
}

/// The marker run that opens at byte `at` of `md` and is cut off, if any: a run of `*`, `_`, `~`
/// or a backtick, not after a letter or digit, followed by text that is not whitespace. Its
/// length in bytes and the style it opens: two or more `*`/`_` bold, an odd count italic. A lone
/// `*` followed by a space, or one inside a word, opens nothing and stays.
fn opener(md: &str, at: usize) -> Option<(usize, Style)> {
    let mark = *md.as_bytes().get(at)?;
    if !matches!(mark, b'*' | b'_' | b'~' | b'`') {
        return None;
    }
    let before = md[..at].chars().next_back();
    if before.is_some_and(|c| c.is_alphanumeric()) {
        return None;
    }
    let len = md.as_bytes()[at..]
        .iter()
        .take_while(|b| **b == mark)
        .count();
    let next = md[at + len..].chars().next()?;
    if next.is_whitespace() {
        return None;
    }
    let style = match mark {
        b'~' => Style {
            strike: true,
            ..Style::default()
        },
        b'`' => Style {
            code: true,
            ..Style::default()
        },
        _ => Style {
            bold: len >= 2,
            italic: len % 2 == 1,
            ..Style::default()
        },
    };
    Some((len, style))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link_color() -> Color {
        Color::srgb_u8(0, 0, 255)
    }

    fn plain(md: &str) -> String {
        line(md).text
    }

    fn styled(md: &str) -> Vec<(String, Style)> {
        line(md)
            .styled()
            .into_iter()
            .map(|(t, s)| (t.to_owned(), s))
            .collect()
    }

    fn bold() -> Style {
        Style {
            bold: true,
            ..Style::default()
        }
    }

    #[test]
    fn a_bold_start_reads_as_running_text_with_only_the_bold_styled() {
        let l = line("**Bold start.** More\n\nSecond paragraph");
        assert_eq!(l.text, "Bold start. More Second paragraph");
        assert_eq!(
            styled("**Bold start.** More\n\nSecond paragraph"),
            [("Bold start.".to_owned(), bold())]
        );
    }

    #[test]
    fn a_heading_is_bold_and_its_block_ends_with_a_space() {
        assert_eq!(plain("# Title\n\nbody"), "Title body");
        assert_eq!(styled("# Title\n\nbody"), [("Title".to_owned(), bold())]);
    }

    #[test]
    fn list_items_join_without_bullets() {
        assert_eq!(plain("- one\n- two\n- three"), "one two three");
    }

    #[test]
    fn a_link_is_its_label_and_its_colour_is_the_link_role() {
        let l = line("see [the docs](https://example.com) now");
        assert_eq!(l.text, "see the docs now");
        let link = Style {
            link: true,
            ..Style::default()
        };
        assert_eq!(
            styled("see [the docs](https://example.com) now"),
            [("the docs".to_owned(), link)]
        );
        let spans = l.spans(link_color());
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].color, Some(link_color()));
    }

    #[test]
    fn italic_strikethrough_and_inline_code_are_styled() {
        assert_eq!(
            styled("*it* ok"),
            [(
                "it".to_owned(),
                Style {
                    italic: true,
                    ..Style::default()
                }
            )]
        );
        let gone = line("~~gone~~ kept");
        assert_eq!(gone.text, "gone kept");
        assert_eq!(gone.strikes(), [(0, 4, None)]);
        assert_eq!(
            styled("`x = 1` done"),
            [(
                "x = 1".to_owned(),
                Style {
                    code: true,
                    ..Style::default()
                }
            )]
        );
    }

    #[test]
    fn a_table_is_its_cells_in_order() {
        assert_eq!(plain("| a | b |\n|---|---|\n| c | d |"), "a b c d");
    }

    #[test]
    fn an_unclosed_bold_marker_drops_and_bolds_to_the_end() {
        let l = line("**Health and cost, Saturday");
        assert_eq!(l.text, "Health and cost, Saturday");
        assert_eq!(
            styled("**Health and cost, Saturday"),
            [("Health and cost, Saturday".to_owned(), bold())]
        );
    }

    #[test]
    fn a_lone_star_stays() {
        assert_eq!(plain("5 * 3 = 15"), "5 * 3 = 15");
        assert!(styled("5 * 3 = 15").is_empty());
        assert_eq!(plain("5*3"), "5*3");
    }

    #[test]
    fn accented_letters_before_bold_keep_the_span_on_its_bytes() {
        let l = line("café **gras** fin");
        assert_eq!(l.text, "café gras fin");
        let start = "café ".len();
        assert_eq!(l.styled(), [("gras", bold())]);
        assert_eq!(l.spans(link_color())[0].start as usize, start);
        assert_eq!(l.spans(link_color())[0].end as usize, start + "gras".len());
    }

    #[test]
    fn an_image_alone_falls_back_to_the_source_collapsed() {
        assert_eq!(plain("![alt](x.png)"), "![alt](x.png)");
        assert!(styled("![alt](x.png)").is_empty());
        assert_eq!(plain("  ---  "), "---");
    }

    #[test]
    fn an_unclosed_bold_after_punctuation_drops_its_marker() {
        assert_eq!(plain("See (**unfinished"), "See (unfinished");
        assert_eq!(
            styled("See (**unfinished"),
            [("unfinished".to_owned(), bold())]
        );
    }

    #[test]
    fn each_style_reaches_its_rune_span_attribute() {
        let l = line("**b** *i* `c`");
        assert_eq!(l.text, "b i c");
        let spans = l.spans(link_color());
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].weight, Some(700.0));
        assert!(!spans[0].italic && !spans[0].mono);
        assert_eq!(spans[1].weight, None);
        assert!(spans[1].italic && !spans[1].mono);
        assert!(spans[2].mono && !spans[2].italic);
        assert_eq!(spans[2].weight, None);
    }
}
