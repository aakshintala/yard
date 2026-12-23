//! The words a notification to the app shows of a post (app.md, Encrypted
//! notifications; D-1505-1). [`of`] makes them: the post's text as plain
//! words, or what a post with no words holds. [`plain`] reads Markdown as
//! words and [`cut_words`] cuts them. They go only in the sealed part of a
//! payload ([`super::apns::seal`]).

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::store::{FileKind, FileRow, Post, PostKind, QuestionBody};

/// The message is cut to this many bytes, its "…" included.
pub const TEXT_MAX_BYTES: usize = 400;

/// What a post holds beside words, when it matters which came first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Code,
    Table,
}

/// The message of `post`, which carries `files`: for a question what is
/// asked, for a card (a post `yardd` wrote by the card rule) its first line,
/// for any other post its words. With no words: its files by name, else
/// "Code" or "Table", whichever comes first. Empty when nothing is left.
/// Cut to [`TEXT_MAX_BYTES`].
pub fn of(post: &Post, files: &[FileRow]) -> String {
    let asked = (post.kind == PostKind::Question)
        .then(|| QuestionBody::parse(&post.body).ok())
        .flatten()
        .map(|question| question.title);
    let body = asked.as_deref().unwrap_or(&post.body);
    let first = post
        .detail
        .is_some()
        .then(|| body.trim_start().lines().next().unwrap_or(""))
        .map(plain)
        .filter(|line| !line.is_empty());
    let (words, block) = match first {
        Some(line) => (line, None),
        None => read(body),
    };
    let words = if !words.is_empty() {
        words
    } else if let Some(named) = names(files) {
        named
    } else {
        match block {
            Some(Block::Code) => "Code".to_string(),
            Some(Block::Table) => "Table".to_string(),
            None => String::new(),
        }
    };
    cut_words(&words, TEXT_MAX_BYTES)
}

/// `markdown` as plain words on one line: no Markdown marks, link targets,
/// code blocks or tables, and line breaks as spaces.
pub fn plain(markdown: &str) -> String {
    read(markdown).0
}

fn read(markdown: &str) -> (String, Option<Block>) {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut words = String::new();
    let mut first = None;
    let mut hidden = 0usize;
    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                first.get_or_insert(Block::Code);
                hidden += 1;
            }
            Event::Start(Tag::Table(_)) => {
                first.get_or_insert(Block::Table);
                hidden += 1;
            }
            Event::End(TagEnd::CodeBlock | TagEnd::Table) => {
                hidden -= 1;
                words.push(' ');
            }
            _ if hidden > 0 => {}
            Event::Text(text) | Event::Code(text) => words.push_str(&text),
            // A post names a type such as `Vec<String>` as often as it holds
            // HTML: kept as written, save a comment.
            Event::Html(html) | Event::InlineHtml(html) => {
                if !html.trim_start().starts_with("<!--") {
                    words.push_str(&html);
                }
            }
            // Marks inside a line split no word.
            Event::Start(
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. },
            )
            | Event::End(
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image,
            ) => {}
            _ => words.push(' '),
        }
    }
    let words: Vec<&str> = words
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    (words.join(" "), first)
}

/// What a post that holds only `files` says; `None` with none.
fn names(files: &[FileRow]) -> Option<String> {
    let files: Vec<&FileRow> = files.iter().filter(|file| !file.removed).collect();
    let first = files.first()?;
    let count = files.len();
    if count > 1 && files.iter().all(|file| unnamed_picture(file)) {
        return Some(format!("{count} pictures"));
    }
    let name = match unnamed_picture(first) {
        true => "Picture",
        false => &first.name,
    };
    Some(match count {
        1 => name.to_string(),
        _ => format!("{name} and {} more", count - 1),
    })
}

/// Whether `file` is an image sent without a name: it has one a client or
/// `yardd` gave it (`pasted-<n>` from the app, `image` from a browser's or a
/// phone's paste, `file` for an empty name).
fn unnamed_picture(file: &FileRow) -> bool {
    let image = matches!(
        file.kind,
        FileKind::Png | FileKind::Jpeg | FileKind::Webp | FileKind::Gif
    );
    let stem = file
        .name
        .rsplit_once('.')
        .map_or(file.name.as_str(), |(stem, _)| stem);
    let pasted = stem
        .strip_prefix("pasted-")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()));
    image && (pasted || stem == "image" || stem == "file")
}

/// `text` cut to at most `max` bytes on a word, ending "…" when cut. A
/// single word over the limit is cut at a character's edge. Empty when `max`
/// has no room for a character and the "…".
pub fn cut_words(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub("…".len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut kept = &text[..end];
    if !text[end..].starts_with(' ')
        && let Some(space) = kept.rfind(' ')
    {
        kept = &kept[..space];
    }
    match kept.trim_end() {
        "" => String::new(),
        kept => format!("{kept}…"),
    }
}
