//! `yard edit` and `yard read --id --history`: revision-checked text edits
//! and the earlier texts they keep. No attachment or delivery changes.
//!
//! Edit it for: The board's edit arguments and history output.

use super::*;

#[derive(Debug, Clone, Args, Serialize, Deserialize)]
pub struct PostEditArgs {
    /// The post to edit, `P-<n>` or `<n>`.
    #[arg(value_parser = super::lessons::parse_post)]
    pub(crate) post: i64,
    /// The revision you read. A conflict returns the current text and revision.
    #[arg(long)]
    pub(crate) at: i64,
    /// The author. Default: the caller; only the author may edit.
    #[arg(long)]
    pub(crate) by: Option<String>,
    /// The replacement text, in Markdown. Attachments stay as they are.
    #[arg(
        long,
        required_unless_present = "text_file",
        conflicts_with = "text_file"
    )]
    pub(crate) text: Option<String>,
    /// A file holding replacement text, or `-` for stdin.
    #[arg(long)]
    pub(crate) text_file: Option<PathBuf>,
}

pub(super) fn edit(
    store: &Store,
    config: &Config,
    args: &PostEditArgs,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let text = match (&args.text, &args.text_file) {
        (Some(text), None) => text.clone(),
        (None, Some(path)) => read_text(path, stdin)?,
        _ => {
            return Err(CliError::Usage(
                "give --text or --text-file, not both".into(),
            ));
        }
    };
    let by = named(&args.by)?;
    super::post_refs::check(store, config, by, &text)?;
    match store.edit_post(args.post, args.at, by, &text) {
        Ok(post) => {
            let text = format!("{}: edited, revision {}", post.id, post.revision);
            Output::new(post, text)
        }
        Err(StoreError::PostRevision {
            post,
            revision,
            text,
        }) => {
            let mut output = Output::new(
                json!({"ok": false, "error": "revision", "post": post, "revision": revision, "text": text}),
                format!("post {post} is at revision {revision}\n{text}"),
            )?;
            output.code = 3;
            Ok(output)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn history(store: &Store, id: i64) -> Result<Output, CliError> {
    let rows = store.post_history(id)?;
    let text = rows
        .iter()
        .map(|row| {
            format!(
                "{}\t{}\t{}\t{}",
                row.revision,
                row.by,
                row.at.0,
                escape(&row.text)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(rows, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(args: &[&str]) -> Command {
        Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args))
            .unwrap()
            .command
    }

    #[test]
    fn edit_and_history_keep_current_reads_and_old_requests_compatible() {
        let (store, _) = crate::store::testing::store();
        let post = store
            .new_post(&NewPost {
                sender: "surveyor".into(),
                addressee: Some("owner".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "original".into(),
            })
            .unwrap();
        let Command::Edit(args) = command(&[
            "edit",
            &post.id.to_string(),
            "--at",
            "1",
            "--by",
            "surveyor",
            "--text-file",
            "-",
        ]) else {
            panic!()
        };
        let config = Config::parse(
            &crate::config::testing::full("yard.db"),
            std::path::Path::new(""),
        )
        .unwrap();
        let output = edit(&store, &config, &args, &mut "changed".as_bytes()).unwrap();
        assert_eq!(output.value["body"], "changed");
        assert_eq!(output.value["revision"], 2);
        assert_eq!(output.value["edited"], true);
        let conflict = edit(&store, &config, &args, &mut "retry".as_bytes()).unwrap();
        assert_eq!(conflict.code, 3);
        assert_eq!(conflict.value["revision"], 2);
        assert_eq!(conflict.value["text"], "changed");
        let read = command(&["read", "--id", &post.id.to_string(), "--history"]);
        let output = super::super::board::read_command(&read, &store).unwrap();
        assert_eq!(output.value[0]["revision"], 1);
        assert_eq!(output.value[0]["text"], "original");
        assert_eq!(output.value[0]["by"], "surveyor");
        let mut legacy =
            serde_json::to_value(command(&["read", "--id", &post.id.to_string()])).unwrap();
        legacy["read"].as_object_mut().unwrap().remove("history");
        let read: Command = serde_json::from_value(legacy).unwrap();
        let output = super::super::board::read_command(&read, &store).unwrap();
        assert_eq!(output.value["body"], "changed");
        assert_eq!(output.value["revision"], 2);
        assert!(output.text.contains("Edited (revision 2)"));
    }

    #[test]
    fn post_edit_spelling_uses_the_edit_command() {
        let command = command(&["post", "edit", "1", "--at", "1", "--text", "x"]);
        let Command::Edit(args) = command else {
            panic!("expected edit")
        };
        assert_eq!(
            (args.post, args.at, args.text.as_deref()),
            (1, 1, Some("x"))
        );
        let parsed = Cli::try_parse_from([
            "yard",
            "--json",
            "--config=post",
            "post",
            "edit",
            "1",
            "--at",
            "1",
            "--text",
            "x",
        ])
        .unwrap();
        let request = super::super::request(&parsed.command).unwrap();
        assert!(matches!(
            request.command,
            Command::Edit(PostEditArgs { post: 1, at: 1, .. })
        ));
        assert!(Cli::try_parse_from(["yard", "post", "edit", "1", "--text", "x"]).is_err());
    }

    #[test]
    fn edit_requires_a_revision_and_history_requires_a_post() {
        assert!(Cli::try_parse_from(["yard", "edit", "1", "--text", "changed"]).is_err());
        assert!(Cli::try_parse_from(["yard", "read", "--for", "surveyor", "--history"]).is_err());
    }
}
