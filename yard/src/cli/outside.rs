//! Role-only outside GitHub draft command. Files are read by the client.
use super::*;

#[derive(Debug, Clone, Subcommand, Serialize, Deserialize)]
pub enum OutsideCommand {
    /// Ask the owner to approve an immutable draft for manual posting.
    Ask {
        #[arg(long)]
        from: String,
        #[arg(long)]
        repo: String,
        /// The personal GitHub login the owner will use to post manually.
        #[arg(long)]
        login: String,
        #[arg(long, required_unless_present = "issue", conflicts_with = "issue")]
        title: Option<String>,
        #[arg(long, required_unless_present = "title", conflicts_with = "title")]
        issue: Option<u64>,
        #[arg(long, required = true)]
        text_file: Option<PathBuf>,
        #[arg(long)]
        why: Option<String>,
        /// Ask inside the thread of this post, the one the draft is about.
        #[arg(long)]
        reply_to: Option<i64>,
        /// With --reply-to, the last post of the thread you have read.
        #[arg(long, requires = "reply_to")]
        seen: Option<i64>,
    },
}

pub(super) fn execute(
    command: &OutsideCommand,
    store: &Store,
    config: &Config,
    input: &mut dyn Read,
) -> Result<Output, CliError> {
    let OutsideCommand::Ask {
        from,
        repo,
        login,
        title,
        issue,
        text_file,
        why,
        reply_to,
        seen,
    } = command;
    if !config.role_names().contains(&from.as_str()) {
        return Err(CliError::Usage("only a configured role may ask".into()));
    }
    if config
        .repos
        .keys()
        .any(|name| name.eq_ignore_ascii_case(repo))
    {
        return Err(CliError::Usage(
            "configured repositories use the App, not outside asks".into(),
        ));
    }
    if title.is_some() == issue.is_some() {
        return Err(CliError::Usage(
            "give exactly one of --title or --issue".into(),
        ));
    }
    let draft = crate::store::outside::OutsideDraft {
        repo: repo.clone(),
        login: login.clone(),
        title: title.clone(),
        issue: *issue,
        text: read_text(
            text_file
                .as_deref()
                .ok_or_else(|| CliError::Usage("give --text-file".into()))?,
            input,
        )?,
        why: why.clone(),
    };
    let question = NewPost {
        sender: from.clone(),
        addressee: Some(OWNER.into()),
        kind: PostKind::Question,
        ticket: None,
        reply_to: *reply_to,
        body: draft.question(),
    };
    let post = store.write_post_seen(&question, &[], (None, None), None, *seen, &[])?;
    let text = post.id.to_string();
    Output::new(post, text)
}
