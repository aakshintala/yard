//! The `yard role` commands `execute_store_on` leaves to the command line: a
//! charter edit, a role's mark, picture and display name, and `yard milestone
//! list`'s lines. A role is added or removed by the service; `role charter apply` is
//! in `roles/charter.rs`.
//!
//! Edit it for: A change to what `yard role` prints or edits.

use super::*;
use crate::dispatcher::Share;

mod charter;

/// The `role` commands `execute_store_on` leaves to this file: a role is
/// added or removed by the service, and a charter edit is applied here.
pub(crate) fn role_rest(
    command: &RoleCommand,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    match command {
        RoleCommand::List | RoleCommand::Show { .. } => {
            let names = match command {
                RoleCommand::Show { role, .. } => {
                    if !config.role_names().contains(&role.as_str()) {
                        return Err(CliError::Usage(format!("unknown role {role}")));
                    }
                    vec![role.as_str()]
                }
                _ => config.role_names(),
            };
            let host = match command {
                RoleCommand::Show { host, .. } => host.as_deref(),
                _ => None,
            };
            let mut rows = Vec::new();
            let mut lines = Vec::new();
            for name in names {
                let machines = store.role_machines(name)?;
                let new_work = super::doctor::new_work(&machines);
                lines.push(format!(
                    "{name}: {}",
                    new_work.as_deref().unwrap_or("default unknown")
                ));
                for active in machines["active"].as_array().into_iter().flatten() {
                    if let Some(id) = active["activation"].as_i64() {
                        let row = store.activation(id)?;
                        lines.push(format!(
                            "  A-{id} {}: {}",
                            row.subject,
                            store.activation_machine_words(&row)?
                        ));
                    }
                }
                for placement in machines["placements"].as_array().into_iter().flatten() {
                    lines.push(format!(
                        "  saved {}: selected {}; generation {}",
                        placement["subject"].as_str().unwrap_or("unknown"),
                        placement["host"].as_str().unwrap_or("unknown"),
                        placement["generation"]
                            .as_i64()
                            .map_or("unknown".into(), |g| g.to_string())
                    ));
                }
                let mut row = json!({"name": name, "machines": machines});
                if let Some(host) = host {
                    let on_host = store.role_work_on(name, host)?;
                    let count = |kind: &str| on_host[kind].as_array().map_or(0, Vec::len);
                    let new_work = if on_host["default"] == true {
                        "default; "
                    } else if on_host["listed"] == true {
                        "in its hosts list; "
                    } else {
                        ""
                    };
                    lines.push(format!(
                        "  on {host}: {new_work}{} sessions; {} helpers; {} threads; {} pending moves; {} lost jobs",
                        count("sessions"),
                        count("helpers"),
                        count("threads"),
                        count("moves"),
                        count("lost")
                    ));
                    row["on_host"] = on_host;
                }
                rows.push(row);
            }
            Output::new(rows, lines.join("\n"))
        }
        RoleCommand::Charter {
            command: CharterCommand::Apply { role, decision, by },
        } => charter::apply(store, config, role, *decision, named(by)?),
        RoleCommand::Add { .. } => Err(CliError::NeedsService("role add")),
        RoleCommand::Remove { .. } => Err(CliError::NeedsService("role remove")),
        RoleCommand::Host { .. } => Err(CliError::NeedsService("role host")),
        RoleCommand::Move { .. } => Err(CliError::NeedsService("role move")),
        RoleCommand::Mark { .. } | RoleCommand::Picture { .. } | RoleCommand::Name { .. } => {
            unreachable!("matched in execute_store_on")
        }
    }
}

impl RoleCommand {
    /// The name a `role` command claims with `--by`, held to the caller's.
    pub(crate) fn claimed(&self) -> Option<&str> {
        match self {
            Self::Mark { by, .. }
            | Self::Picture { by, .. }
            | Self::Charter {
                command: CharterCommand::Apply { by, .. },
            } => by.as_deref(),
            _ => None,
        }
    }
}

/// The `by` of a command whose record carries one: `ack`, `unpark`,
/// `adopt`, `answer`, `settle`, `ticket close`, `ticket tier`, `ticket edit`,
/// `ticket priority`, `miss` and `session record`.
pub(crate) fn by_of(command: &mut Command) -> Option<&mut Option<String>> {
    match command {
        Command::Edit(PostEditArgs { by, .. })
        | Command::Miss(MissArgs { by, .. })
        | Command::Status(StatusArgs {
            note: Some(_), by, ..
        })
        | Command::Milestone {
            command: MilestoneCommand::Rank { by, .. },
        }
        | Command::Session {
            command: SessionCommand::Record { by, .. } | SessionCommand::Reset { by, .. },
        }
        | Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Withdraw { by, .. },
        })
        | Command::Ack(AckArgs { by, .. })
        | Command::Approve(ApproveArgs { by, .. })
        | Command::Pause(PauseArgs { by, .. })
        | Command::Unpark(UnparkArgs { by, .. })
        | Command::Adopt(AdoptArgs { by, .. })
        | Command::Import {
            command: ImportCommand::Github { by, .. },
        }
        | Command::Export(ExportArgs {
            command: Some(ExportCommand::Github { by, .. }),
            ..
        })
        | Command::Answer(AnswerArgs { by, .. })
        | Command::Settle(SettleArgs { by, .. })
        | Command::Finding {
            command: crate::cli::FindingCommand::Cause { by, .. },
        }
        | Command::Decision {
            command:
                DecisionCommand::Record { by, .. }
                | DecisionCommand::Use { by, .. }
                | DecisionCommand::End { by, .. },
        }
        | Command::Job {
            command: JobCommand::Stop { by, .. } | JobCommand::Retool { by, .. },
        }
        | Command::Tools {
            command: ToolsCommand::Deploy { by, .. },
        }
        | Command::Host {
            command: HostCommand::Forget { by, .. } | HostCommand::Resume { by, .. },
        }
        | Command::Alert {
            command: AlertCommand::Hand { by, .. },
        }
        | Command::Lane {
            command: LaneCommand::Stop { by, .. },
        }
        | Command::Ticket {
            command:
                TicketCommand::Close(TicketCloseArgs { by, .. })
                | TicketCommand::Return(TicketReturnArgs { by, .. })
                | TicketCommand::Reopen(TicketReopenArgs { by, .. })
                | TicketCommand::Tier(TicketTierArgs { by, .. })
                | TicketCommand::Edit(EditArgs { by, .. })
                | TicketCommand::Capture(TicketCaptureArgs { by, .. })
                | TicketCommand::Place(TicketPlaceArgs { by, .. })
                | TicketCommand::Priority(TicketPriorityArgs { by, .. })
                | TicketCommand::FixesMain(TicketFixesMainArgs { by, .. })
                | TicketCommand::Hold(HoldArgs { by, .. })
                | TicketCommand::Mark(MarkArgs { by, .. }),
        }
        | Command::Park {
            command: ParkCommand::Move { by, .. },
        }
        | Command::Diagnose {
            command: DiagnoseCommand::Again { by, .. },
        }
        | Command::Note(NoteArgs { by, .. })
        | Command::Page {
            command: PageCommand::Put { by, .. } | PageCommand::Remove { by, .. },
        }
        | Command::Work {
            command:
                WorkCommand::Open { by, .. }
                | WorkCommand::Edit { by, .. }
                | WorkCommand::Hide { by, .. }
                | WorkCommand::Show { by, .. },
        }
        | Command::Topic {
            command:
                TopicCommand::Place { by, .. }
                | TopicCommand::Rename { by, .. }
                | TopicCommand::Attach { by, .. }
                | TopicCommand::Detach { by, .. }
                | TopicCommand::Subscribe { by, .. }
                | TopicCommand::Unsubscribe { by, .. },
        }
        | Command::Activation {
            command: ActivationCommand::Start { by, .. },
        }
        | Command::Role {
            command:
                RoleCommand::Mark { by, .. }
                | RoleCommand::Picture { by, .. }
                | RoleCommand::Name { by, .. }
                | RoleCommand::Charter {
                    command: CharterCommand::Apply { by, .. },
                },
        }
        | Command::Ledger {
            command: LedgerCommand::Measure { by, .. } | LedgerCommand::Outcome { by, .. },
        }
        | Command::File {
            command:
                FileCommand::Get { by, .. }
                | FileCommand::Rm { by, .. }
                | FileCommand::Begin { by, .. }
                | FileCommand::Chunk { by, .. }
                | FileCommand::End { by, .. }
                | FileCommand::Read { by, .. },
        } => Some(by),
        Command::Ticket {
            command: TicketCommand::New(new),
        } => Some(&mut new.by),
        Command::Shelf { command } => command.by_mut(),
        Command::Entry { command } => command.by_mut(),
        _ => None,
    }
}

/// A blank `--label` is refused before anything is written.
pub(super) fn no_blank_label(labels: &[String]) -> Result<(), CliError> {
    match labels.iter().any(|label| label.trim().is_empty()) {
        true => Err(CliError::Usage("the label is blank".to_string())),
        false => Ok(()),
    }
}

/// `yard milestone list`: each repo under its name, its milestones in
/// order with their open and done counts, then its lane share if it has one.
/// `--json` gives that share on each of the repo's rows. Without `all`,
/// finished milestones (no open ticket) are left out, and a last line says
/// how many.
pub(super) fn milestones_shared(
    store: &Store,
    only: Option<&str>,
    shares: &Shares,
    all: bool,
) -> Result<Output, CliError> {
    let rows = store.milestone_list(only)?;
    let unknown = |repo: &str, share: &Share| -> Vec<String> {
        share
            .milestones
            .iter()
            .filter(|name| {
                !rows
                    .iter()
                    .any(|row| row.repo == repo && row.name == **name)
            })
            .cloned()
            .collect()
    };
    let shown: Vec<_> = rows.iter().filter(|row| all || !row.finished()).collect();
    // Every repo with a share is shown, one with no milestone among them.
    let mut repos: BTreeSet<&str> = shown.iter().map(|row| row.repo.as_str()).collect();
    repos.extend(
        shares
            .repos
            .keys()
            .map(String::as_str)
            .filter(|repo| only.is_none_or(|only| only == *repo)),
    );
    let mut lines = Vec::new();
    for repo in repos {
        lines.push(repo.to_string());
        for row in shown.iter().filter(|row| row.repo == repo) {
            lines.push(format!(
                "  {}. {}  {} open, {} done",
                row.rank, row.name, row.open, row.done
            ));
        }
        if let Some(share) = shares.repos.get(repo) {
            lines.push(format!(
                "  share: {}% of lanes for {}; it holds {} of the {} lanes held",
                share.percent,
                share.milestones.join(", "),
                share.set,
                share.all
            ));
            for name in unknown(repo, share) {
                lines.push(format!(
                    "  share names {name}, which is no milestone of {repo}"
                ));
            }
        }
    }
    let hidden = rows.len() - shown.len();
    if lines.is_empty() && hidden == 0 {
        lines.push("no milestones".to_string());
    }
    if !all {
        let noun = if hidden == 1 {
            "milestone"
        } else {
            "milestones"
        };
        lines.push(format!(
            "{hidden} finished {noun} not shown; --all lists them"
        ));
    }
    let mut value = serde_json::to_value(&shown).map_err(StoreError::from)?;
    for (row, listed) in value.as_array_mut().into_iter().flatten().zip(&shown) {
        if let Some(share) = shares.repos.get(&listed.repo) {
            row["share"] = serde_json::json!({
                "milestones": share.milestones,
                "percent": share.percent,
                "lanes": share.set,
                "repo_lanes": share.all,
                "unknown": unknown(&listed.repo, share),
            });
        }
    }
    Output::new(value, lines.join("\n"))
}

/// `yard role mark`: print the set with `list`, print `role`'s mark with
/// neither `glyph` nor `colour`, else set it as `role` itself.
pub(super) fn role_mark(
    store: &Store,
    config: &Config,
    role: Option<&str>,
    glyph: Option<&str>,
    colour: Option<&str>,
    list: bool,
    by: Option<&str>,
) -> Result<Output, CliError> {
    let set = crate::store::mark_set();
    if list {
        let names = serde_json::json!({
            "glyphs": set.glyphs.iter().map(|g| &g.name).collect::<Vec<_>>(),
            "colours": set.colours.iter().map(|c| &c.name).collect::<Vec<_>>(),
        });
        return Output::new(names, set.listing());
    }
    let role = role.ok_or_else(|| CliError::Usage("give --role".to_string()))?;
    let roles = config.role_names();
    if glyph.is_none() && colour.is_none() {
        let marks = store.marks(&roles)?;
        let mark = marks
            .get(role)
            .ok_or_else(|| CliError::Usage(format!("{role} is not a configured role")))?;
        let text = format!(
            "{} {}{}",
            mark.mark.colour,
            mark.mark.glyph,
            if mark.picked { "" } else { " (derived)" }
        );
        return Output::new(mark.clone(), text);
    }
    let change = store.set_mark(&roles, role, glyph, colour, by.unwrap_or(role))?;
    let text = format!(
        "{}: {} {} (was {} {})",
        change.role, change.new.colour, change.new.glyph, change.old.colour, change.old.glyph
    );
    Output::new(change, text)
}

/// `yard role name`: set `by`'s own display name to `text`, or clear it.
pub(super) fn role_name(
    store: &Store,
    config: &Config,
    text: Option<&str>,
    clear: bool,
    by: Option<&str>,
) -> Result<Output, CliError> {
    let role = by.ok_or_else(|| CliError::Usage("give --by".to_string()))?;
    let roles = config.role_names();
    if !roles.contains(&role) {
        return Err(CliError::Usage(format!(
            "{role} is not a configured role: only a role has a display name"
        )));
    }
    if clear {
        let had = store.clear_role_name(role)?;
        let said = match had {
            true => format!("{role}: name cleared"),
            false => format!("{role} has no name"),
        };
        return Output::new(serde_json::json!({ "role": role, "cleared": had }), said);
    }
    let name = text.ok_or_else(|| CliError::Usage("give a name or --clear".to_string()))?;
    store.set_role_name(role, name, &roles)?;
    Output::new(
        serde_json::json!({ "role": role, "name": name }),
        format!("{role}: name set to {name}"),
    )
}

/// `yard role picture`: set `by`'s own picture from `file`, or clear it;
/// with `small`, the close-up of it.
/// `-` is the file as [`request`] sends it: its bytes in base64 on stdin.
pub(super) fn role_picture(
    store: &Store,
    config: &Config,
    file: Option<&Path>,
    (clear, small): (bool, bool),
    by: Option<&str>,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let name = by.ok_or_else(|| CliError::Usage("give --by".to_string()))?;
    if !config.role_names().contains(&name) {
        return Err(CliError::Usage(format!(
            "{name} is not a configured role: a role sets its own picture, the owner theirs on the console"
        )));
    }
    if clear {
        let had = match small {
            true => store.clear_small_picture(name, name)?,
            false => store.clear_picture(name, name)?,
        };
        let what = if small { "close-up" } else { "picture" };
        let text = match had {
            true => format!("{name}: {what} cleared"),
            false => format!("{name} has no {what}"),
        };
        return Output::new(serde_json::json!({ "name": name, "cleared": had }), text);
    }
    let path = file.ok_or_else(|| CliError::Usage("give a file or --clear".to_string()))?;
    let bytes = match path.as_os_str() == "-" {
        true => {
            use base64::Engine as _;
            let mut text = String::new();
            stdin.read_to_string(&mut text).map_err(CliError::Body)?;
            base64::engine::general_purpose::STANDARD
                .decode(text.trim())
                .map_err(|_| CliError::Usage("stdin is not the picture in base64".to_string()))?
        }
        false => std::fs::read(path).map_err(CliError::Body)?,
    };
    let set = match small {
        true => store.set_small_picture(name, &bytes, name)?,
        false => store.set_picture(name, &bytes, name)?,
    };
    let mut text = format!(
        "{name}: {} set, {} {} by {} pixels, {} KB",
        if small { "close-up" } else { "picture" },
        set.mime,
        set.width,
        set.height,
        set.size.div_ceil(1024)
    );
    if set.small_cleared {
        text.push_str("; the close-up showed the old picture and is cleared");
    }
    Output::new(set, text)
}
