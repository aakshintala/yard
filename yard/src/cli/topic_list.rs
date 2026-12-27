//! `yard topic list --between roles` (console-api.md, Read endpoints,
//! `GET /api/topics`, `between=roles`): the threads between roles, from the
//! store query that read pages through ([`Store::between_roles`]), so both
//! give the same threads in the same order, 50 to a page.
//!
//! Edit it for: what the command prints.

use super::*;

/// The one value `--between` takes.
pub(crate) const BETWEEN_ROLES: &str = "roles";

/// A page below `before`: one line per thread, root id, latest post id,
/// the roles who wrote in it and the title, then `next_before: <id>` or
/// `next_before: -`.
pub(super) fn topic_list(
    store: &Store,
    config: &Config,
    between: &str,
    before: Option<i64>,
) -> Result<Output, CliError> {
    // The socket skips clap's `value_parser`, so check the value here.
    if between != BETWEEN_ROLES {
        return Err(CliError::Usage(format!(
            "topic list takes --between roles, not --between {between}"
        )));
    }
    let roles = config.role_names();
    let page = store.between_roles(&roles, before)?;
    let mut threads = Vec::new();
    let mut lines = Vec::new();
    for (root, latest) in &page.threads {
        let topic = store.topic(*root)?;
        let mut wrote: Vec<&str> = Vec::new();
        for post in std::iter::once(&topic.root).chain(&topic.replies) {
            let sender = post.sender.as_str();
            if post.kind != PostKind::Event && roles.contains(&sender) && !wrote.contains(&sender) {
                wrote.push(sender);
            }
        }
        let title = topic.title();
        lines.push(format!("{root} {latest} {} {title}", wrote.join(",")));
        threads.push(json!({
            "root": root,
            "latest": latest,
            "roles": wrote,
            "title": title,
        }));
    }
    lines.push(match page.next_before {
        Some(next) => format!("next_before: {next}"),
        None => "next_before: -".to_string(),
    });
    Output::new(
        json!({ "threads": threads, "next_before": page.next_before }),
        lines.join("\n"),
    )
}
