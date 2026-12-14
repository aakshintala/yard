//! `yard export --topic <id>` (contracts.md, Board): a thread as Markdown.
//! A read: yardd renders it from the store, moving no pickup and writing
//! nothing; the client prints it or writes it to `--out`.

use std::io::Write as _;
use std::path::Path;

use serde_json::json;

use super::{CliError, Output};
use crate::store::{Post, PostKind, QuestionBody, Store, Topic, WorkKind, format_at};

/// The thread any post `id` is in, as Markdown. An unknown thread is
/// refused with the error `yard read --topic` gives.
pub fn export_topic(store: &Store, id: i64) -> Result<Output, CliError> {
    let topic = store.topic(id)?;
    let place = match store.work_of(topic.root.id)? {
        Some(work) if work.kind == WorkKind::Stream => format!("Stream: {}", work.name),
        Some(work) => format!("Work: {}", work.name),
        None => "Channel: General".to_string(),
    };
    let posts: Vec<&Post> = std::iter::once(&topic.root).chain(&topic.replies).collect();
    let mut replaced = Vec::with_capacity(posts.len());
    for post in &posts {
        replaced.push(store.replaced_by(post.id)?);
    }
    let text = markdown(&topic, &place, &replaced);
    Output::raw(json!({ "topic": topic.root.id, "markdown": text }), text)
}

/// The Markdown of `topic`: `replaced[i]` is the replacement that stands
/// for its `i`th post, the root first.
pub(super) fn markdown(topic: &Topic, place: &str, replaced: &[Option<i64>]) -> String {
    let posts: Vec<&Post> = std::iter::once(&topic.root).chain(&topic.replies).collect();
    let last = posts.last().map_or(topic.root.at, |post| post.at);
    let mut out = format!(
        "# {}\n\n{place} · {} to {} (UTC)\n",
        topic.title(),
        format_at(topic.root.at),
        format_at(last)
    );
    for (post, replaced) in posts.iter().zip(replaced) {
        out.push_str(&format!(
            "\n## {} → {}, {}, #{}",
            post.sender,
            post.addressee,
            format_at(post.at),
            post.id
        ));
        if let Some(to) = post.reply_to {
            out.push_str(&format!(" (reply to #{to})"));
        }
        if let Some(by) = replaced {
            out.push_str(&format!(" (replaced by #{by})"));
        }
        out.push_str("\n\n");
        // A headline stored apart from the body (a yardd card's, or a
        // role's `--headline`) is printed; one that is the body's own
        // first line, or a question's title, is not printed twice.
        if post.kind != PostKind::Question
            && let Some(headline) = post.headline.as_deref().filter(|line| {
                !line.is_empty() && post.body.lines().next().map(str::trim) != Some(*line)
            })
        {
            out.push_str(&format!("**{headline}**\n\n"));
        }
        match question(post, &posts) {
            Some(text) => out.push_str(&text),
            None => out.push_str(&post.body),
        }
        out.push('\n');
        if let Some(detail) = post.detail.as_deref().filter(|detail| !detail.is_empty()) {
            out.push_str(&format!(
                "\n<details>\n<summary>Detail</summary>\n\n{}\n\n</details>\n",
                detail
            ));
        }
    }
    out
}

/// A question post rendered: the title in bold, the context as a
/// paragraph, the options as a list with the chosen one marked once an
/// answer in the thread names it, and the recommendation. None for any
/// other post, and for a question whose body is not the question JSON.
fn question(post: &Post, posts: &[&Post]) -> Option<String> {
    if post.kind != PostKind::Question {
        return None;
    }
    let question = QuestionBody::parse(&post.body).ok()?;
    // An answer is stored as `<key>. <label>`, then the owner's words.
    // An answer to the root may reply to any post in the topic but an
    // inner question (`Store::answer_rules`); one to an inner question
    // replies to it.
    let is_root = post.topic.is_none();
    let inner = |id: i64| {
        posts.iter().any(|other| {
            other.id == id && other.kind == PostKind::Question && other.topic.is_some()
        })
    };
    let answer = posts.iter().find(|reply| {
        reply.kind == PostKind::Answer
            && reply
                .reply_to
                .is_some_and(|to| to == post.id || (is_root && !inner(to)))
    });
    let chosen = |key: &str| {
        answer.is_some_and(|answer| {
            let first = answer.body.lines().next().unwrap_or_default();
            first == key || first.starts_with(&format!("{key}. "))
        })
    };
    let mut out = format!("**{}**\n", question.title);
    if !question.context.is_empty() {
        out.push_str(&format!("\n{}\n", question.context.join(" ")));
    }
    out.push('\n');
    for option in &question.options {
        out.push_str(&format!("- {}. {}", option.key, option.label));
        if option.recommended {
            out.push_str(" (recommended)");
        }
        if chosen(&option.key) {
            out.push_str(" **(chosen)**");
        }
        out.push('\n');
        // The option argued in prose, a paragraph each, or the older form's
        // arguments for and against, indented under its item.
        let argued = [
            (None, Some(&option.body)),
            (Some("For"), option.for_.as_ref()),
            (Some("Against"), option.against.as_ref()),
        ];
        for (label, lines) in argued {
            for line in lines.into_iter().flatten() {
                match label {
                    Some(label) => out.push_str(&format!("\n  {label}: {line}\n")),
                    None => out.push_str(&format!("\n  {line}\n")),
                }
            }
        }
    }
    if !question.recommendation.is_empty() {
        out.push_str(&format!("\nRecommendation: {}\n", question.recommendation));
    }
    for diff in &question.diffs {
        out.push_str(&format!(
            "\n`{}`:\n\n```diff\n{}\n```\n",
            diff.path,
            diff.text.trim_end()
        ));
    }
    Some(out.trim_end().to_string())
}

/// `--out`: write the Markdown yardd answered with to `out`, refusing a
/// file that exists unless `force`, and print what was written.
pub fn write_out(mut output: Output, out: &Path, force: bool) -> Result<Output, CliError> {
    let refused = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => CliError::Usage(format!(
            "{} exists; give --force to overwrite it",
            out.display()
        )),
        _ => CliError::Usage(format!("{}: {error}", out.display())),
    };
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(force)
        .create_new(!force)
        .truncate(true)
        .open(out)
        .map_err(refused)?;
    file.write_all(output.text.as_bytes()).map_err(refused)?;
    output.value["out"] = json!(out.display().to_string());
    output.text = format!("wrote {}", out.display());
    output.raw = false;
    Ok(output)
}
