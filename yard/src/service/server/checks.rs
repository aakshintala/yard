//! Checks on a request's command before it runs: reserved names, paths, and the names a command claims;
//! whether one waits for a deploy to be confirmed; and whether one that ran wakes the dispatcher.

use crate::cli::{
    ActivationCommand, CliError, Command, CommitmentCommand, DecisionCommand, DiagnoseCommand,
    HostCommand, ImportCommand, JobCommand, LaneCommand, LessonCommand, ParkCommand, PushCommand,
    RoleCommand, SessionCommand, TicketCommand, TokenCommand, ToolsCommand, TopicCommand,
    WorkCommand,
};

use super::*;

/// Refuse a command that names `owner` as the actor it writes as, from
/// every peer, admin included, under every `enforce` value: an owner write
/// needs the passkey, so it comes only from the console. `post --from` and
/// `close --by` refuse `admin` too: `admin` is an actor, not a name to write
/// on the board under. Elsewhere admin may still name itself. Runs on the
/// request as sent, before yardd fills an absent `--by` with the actor.
pub(super) fn refuse_reserved(command: &Command) -> Result<(), CliError> {
    let board = matches!(
        command,
        Command::Post(crate::cli::PostArgs { .. })
            | Command::Edit(_)
            | Command::Resolve(_)
            | Command::Card(crate::cli::CardArgs {
                command: crate::cli::CardCommand::Withdraw { .. },
            })
            | Command::React(_)
            | Command::Work { .. }
            | Command::Topic { .. }
    );
    // `yardd` resolves its own threads when their causes end, never at a
    // caller's word.
    if matches!(command, Command::Resolve(ResolveArgs { by, .. }) if by == "yardd") {
        return Err(CliError::Service(
            "yardd takes no resolve from yardd on the socket; yardd resolves its own threads \
             when their causes end"
                .into(),
        ));
    }
    // A ticket yardd filed is its own failure report and gets no note: like
    // `owner`, `yardd` is reserved, and no caller files one as yardd under
    // any `enforce` value. yardd files its own in the store, not here.
    if matches!(command, Command::Ticket { command: TicketCommand::New(new) } if new.by.as_deref() == Some("yardd"))
    {
        return Err(CliError::Service(
            "yardd takes no ticket filed by yardd on the socket; yardd is reserved and files its own".into(),
        ));
    }
    match claimed_name(command) {
        Some(name) if name == crate::store::OWNER || (board && name == "admin") => {
            Err(CliError::Service(format!(
                "yardd takes no {} from {name} on the socket; the owner writes from the console",
                command_word(command)
            )))
        }
        _ => Ok(()),
    }
}

/// The field of `command` that names a file, when one does. The socket
/// carries content only: the client reads a file and sends its text as
/// stdin, and yardd never opens a path a caller names, which could be any
/// file yardd can read. The match lists every command, so a new one that
/// carries a path is decided here.
pub(super) fn names_a_path(command: &Command) -> Option<&'static str> {
    match command {
        // The client sends the file's text; with none, yardd would open it.
        Command::Pipeline {
            command: crate::cli::PipelineCommand::Check { text: None, .. },
        } => Some("file"),
        Command::Pipeline { .. } => None,
        Command::Page {
            command:
                crate::cli::PageCommand::Check { file } | crate::cli::PageCommand::Fill { file, .. },
        } => (file.as_os_str() != "-").then_some("file"),
        Command::Report {
            command: crate::cli::ReportCommand::Write { file, .. },
        } => file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "file"),
        Command::Role {
            command: crate::cli::RoleCommand::Picture { file, .. },
        } => file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "file"),
        Command::Role {
            command: crate::cli::RoleCommand::Add { charter, .. },
        } => (charter.as_os_str() != "-").then_some("charter"),
        Command::Ticket { command } => match command {
            TicketCommand::New(new) => new
                .body_file
                .as_ref()
                .filter(|path| path.as_os_str() != "-")
                .map(|_| "body_file"),
            TicketCommand::Edit(crate::cli::EditArgs { body_file, .. })
            | TicketCommand::Capture(TicketCaptureArgs { body_file, .. }) => body_file
                .as_ref()
                .filter(|path| path.as_os_str() != "-")
                .map(|_| "body_file"),
            TicketCommand::Show(_)
            | TicketCommand::Template(_)
            | TicketCommand::List(_)
            | TicketCommand::Label(_)
            | TicketCommand::Milestone(_)
            | TicketCommand::Hold(crate::cli::HoldArgs { .. })
            | TicketCommand::Ready
            | TicketCommand::Place(_)
            | TicketCommand::Close(_)
            | TicketCommand::Return(_)
            | TicketCommand::Reopen(_)
            | TicketCommand::Tier(_)
            | TicketCommand::Priority(_)
            | TicketCommand::FixesMain(_)
            | TicketCommand::Mark(crate::cli::MarkArgs { .. })
            | TicketCommand::Block(_)
            | TicketCommand::Unblock(_) => None,
        },
        // A post's files go up in chunks first and travel as ids.
        Command::Post(crate::cli::PostArgs { files, .. }) if !files.is_empty() => Some("file"),
        // The client reads a card file and sends its text as `card_body`.
        Command::Post(crate::cli::PostArgs { card: Some(_), .. }) => Some("card"),
        // `card check` is local: the client opens the file, never yardd.
        Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Check { .. },
        }) => Some("file"),
        Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Withdraw { .. },
        }) => None,
        Command::File {
            command: crate::cli::FileCommand::Get { .. },
        } => Some("out"),
        Command::File { .. } => None,
        Command::Answer(crate::cli::AnswerArgs { text_file, .. })
        | Command::Edit(crate::cli::PostEditArgs { text_file, .. })
        | Command::Post(crate::cli::PostArgs { text_file, .. }) => text_file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "text_file"),
        Command::Unpark(crate::cli::UnparkArgs {
            ruling_file, body, ..
        }) => [(ruling_file, "ruling_file"), (body, "body")]
            .into_iter()
            .find(|(path, _)| path.as_ref().is_some_and(|path| path.as_os_str() != "-"))
            .map(|(_, field)| field),
        Command::Entry {
            command: crate::cli::EntryCommand::Set { file, .. },
        } => file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "file"),
        Command::Entry { .. } => None,
        Command::Import {
            command: ImportCommand::Github { parks, .. },
        } => parks
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "parks"),
        Command::Park {
            command: ParkCommand::Bundle { out, .. },
        } => (out.as_os_str() != "-").then_some("out"),
        Command::Job {
            command: JobCommand::End { form, .. },
        } => form
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "form"),
        Command::Job {
            command: JobCommand::Run { prompt_file, .. },
        } => prompt_file
            .as_ref()
            .filter(|path| path.as_os_str() != "-")
            .map(|_| "prompt_file"),
        // The caller writes `--out`; the client sends none.
        Command::Export(ExportArgs { out, .. }) => out.as_ref().map(|_| "out"),
        Command::Claim(_)
        | Command::Decision { .. }
        | Command::Milestone { .. }
        | Command::Settle(_)
        | Command::Finding { .. }
        | Command::Run(_)
        | Command::Events(_)
        | Command::Ack(_)
        | Command::Approve(_)
        | Command::Adopt(_)
        | Command::Park { .. }
        | Command::Diagnose { .. }
        | Command::Note(_)
        | Command::Pause(_)
        | Command::Resume(_)
        | Command::Caps(_)
        | Command::Set(_)
        | Command::Settings
        | Command::Status(_)
        | Command::Read(crate::cli::ReadArgs { .. })
        | Command::Resolve(_)
        | Command::React(_)
        | Command::Wait(_)
        | Command::Work { .. }
        | Command::Topic { .. }
        | Command::Role {
            command:
                crate::cli::RoleCommand::Mark { .. }
                | crate::cli::RoleCommand::Name { .. }
                | crate::cli::RoleCommand::Remove { .. }
                | crate::cli::RoleCommand::Charter { .. },
        }
        | Command::Token { .. }
        | Command::Owner { .. }
        | Command::Push { .. }
        | Command::Commitment { .. }
        | Command::Lesson { .. }
        | Command::Archive { .. }
        | Command::Miss(_)
        | Command::Session { .. }
        | Command::Journal { .. }
        | Command::Shelf { .. }
        | Command::Search(crate::cli::SearchArgs { .. })
        | Command::Query(_)
        | Command::Find(_)
        | Command::Activation { .. }
        | Command::Improve { .. }
        | Command::Ledger { .. }
        | Command::Job { .. }
        | Command::Build(_)
        | Command::Backup { .. }
        | Command::Tools { .. }
        | Command::Deploy { .. }
        | Command::Host { .. }
        | Command::Alert { .. }
        | Command::Review { .. }
        | Command::Config { .. }
        | Command::Restart { .. }
        | Command::Lane { .. }
        | Command::GhToken(_)
        | Command::Gh(_)
        | Command::Credential(_)
        | Command::Waits(_)
        | Command::Stats { .. }
        | Command::Flake { .. }
        | Command::Guide { .. }
        | Command::Check { .. } => None,
    }
}

/// The line a resume posts, or why it is refused: a role may not lift the
/// owner's pause, and lifting another name's pause needs a reason.
pub(super) fn resume_line(
    name: &str,
    paused_by: &str,
    role: bool,
    why: Option<&str>,
) -> Result<String, CliError> {
    if role && paused_by == crate::store::OWNER {
        return Err(CliError::Service(
            "the owner paused launching: a role does not lift it; ask the owner".to_string(),
        ));
    }
    match why {
        Some(why) => Ok(format!("Resumed launching: {why}")),
        None if paused_by.is_empty() || paused_by == name => Ok("Resumed launching".to_string()),
        None => Err(CliError::Usage(format!(
            "{paused_by} paused launching: give --why, which is sent to them"
        ))),
    }
}

/// The command's name, as it is serialized: `ticket`, `claim`, `token`.
pub(super) fn command_word(command: &Command) -> String {
    match serde_json::to_value(command) {
        Ok(serde_json::Value::String(word)) => word,
        Ok(serde_json::Value::Object(map)) => map.keys().next().cloned().unwrap_or_default(),
        _ => String::new(),
    }
}

/// The command's words down to its subcommand: `ticket new`, `unpark`.
pub(super) fn command_words(command: &Command) -> String {
    let mut words = Vec::new();
    let mut value = serde_json::to_value(command).unwrap_or_default();
    loop {
        match value {
            serde_json::Value::String(word) => {
                words.push(word);
                break;
            }
            serde_json::Value::Object(mut map) => {
                let Some(word) = map.keys().next().cloned() else {
                    break;
                };
                words.push(word.clone());
                // The fields of a subcommand sit under `command`.
                value = match map.remove(&word) {
                    Some(serde_json::Value::Object(mut fields)) => {
                        fields.remove("command").unwrap_or_default()
                    }
                    _ => serde_json::Value::Null,
                };
            }
            _ => break,
        }
    }
    words.join(" ")
}

/// `commitment add` and `lesson add`: their `--role` is the row's owner.
pub(super) fn adds_for_a_role(command: &Command) -> bool {
    matches!(
        command,
        Command::Commitment {
            command: CommitmentCommand::Add { .. }
        } | Command::Lesson {
            command: LessonCommand::Add { .. }
        }
    )
}

/// A file upload's `--by`: admin uploads for the role it posts `--from`
/// (t-837); every other caller's `--by` is held to its own name.
pub(super) fn uploads_a_file(command: &Command) -> bool {
    matches!(
        command,
        Command::File {
            command: crate::cli::FileCommand::Begin { .. }
                | crate::cli::FileCommand::Chunk { .. }
                | crate::cli::FileCommand::End { .. }
        }
    )
}

/// The actor a command names by argument, when it names one: `--by` on
/// `ack`, `unpark`, `adopt`, `answer`, `settle`, `pause`, `close`,
/// `ticket close`, `ticket tier`, `ticket edit` and `ticket priority`, `--from` on `post`, `--role` on `status`,
/// `commitment add` and `lesson add`, and `--by` on `miss` and
/// `session record`. A `--holder` is not the caller's name: the table
/// decides who may give one.
pub(super) fn claimed_name(command: &Command) -> Option<&str> {
    match command {
        Command::Edit(crate::cli::PostEditArgs { by, .. })
        | Command::Ack(AckArgs { by, .. })
        | Command::Approve(ApproveArgs { by, .. })
        | Command::Unpark(crate::cli::UnparkArgs { by, .. })
        | Command::Adopt(AdoptArgs { by, .. })
        | Command::Import {
            command: ImportCommand::Github { by, .. },
        }
        | Command::Export(ExportArgs {
            command: Some(crate::cli::ExportCommand::Github { by, .. }),
            ..
        })
        | Command::Answer(crate::cli::AnswerArgs { by, .. })
        | Command::Settle(crate::cli::SettleArgs { by, .. })
        | Command::Finding {
            command: crate::cli::FindingCommand::Cause { by, .. },
        }
        | Command::Decision {
            command:
                DecisionCommand::Record { by, .. }
                | DecisionCommand::Use { by, .. }
                | DecisionCommand::End { by, .. },
        }
        | Command::Milestone {
            command: crate::cli::MilestoneCommand::Rank { by, .. },
        }
        | Command::Pause(PauseArgs { by, .. })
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
            command: crate::cli::AlertCommand::Hand { by, .. },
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
                | TicketCommand::Edit(crate::cli::EditArgs { by, .. })
                | TicketCommand::Capture(TicketCaptureArgs { by, .. })
                | TicketCommand::Place(TicketPlaceArgs { by, .. })
                | TicketCommand::Priority(TicketPriorityArgs { by, .. })
                | TicketCommand::FixesMain(TicketFixesMainArgs { by, .. })
                | TicketCommand::Hold(crate::cli::HoldArgs { by, .. })
                | TicketCommand::Mark(crate::cli::MarkArgs { by, .. }),
        }
        | Command::Park {
            command: ParkCommand::Move { by, .. },
        }
        | Command::Diagnose {
            command: DiagnoseCommand::Again { by, .. },
        }
        | Command::Note(NoteArgs { by, .. })
        | Command::Work {
            command:
                WorkCommand::Open { by, .. }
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
        | Command::Ledger {
            command:
                crate::cli::LedgerCommand::Measure { by, .. }
                | crate::cli::LedgerCommand::Outcome { by, .. },
        }
        | Command::File {
            command:
                crate::cli::FileCommand::Get { by, .. }
                | crate::cli::FileCommand::Rm { by, .. }
                | crate::cli::FileCommand::Begin { by, .. }
                | crate::cli::FileCommand::Chunk { by, .. }
                | crate::cli::FileCommand::End { by, .. }
                | crate::cli::FileCommand::Read { by, .. },
        } => by.as_deref(),
        Command::Ticket {
            command: TicketCommand::New(new),
        } => new.by.as_deref(),
        Command::Role { command } => command.claimed(),
        Command::Shelf { command } => command.claimed(),
        Command::Report { command } => Some(command.claimed()),
        Command::Card(crate::cli::CardArgs {
            command: crate::cli::CardCommand::Withdraw { by, .. },
        }) => by.as_deref(),
        Command::Entry { command } => command.claimed(),
        Command::Resolve(ResolveArgs { by: name, .. })
        | Command::Post(crate::cli::PostArgs { from: name, .. })
        | Command::React(crate::cli::ReactArgs { from: name, .. }) => Some(name),
        Command::Status(StatusArgs { role, by, .. }) => role.as_deref().or(by.as_deref()),
        Command::Commitment {
            command: CommitmentCommand::Add { role, .. },
        }
        | Command::Lesson {
            command: LessonCommand::Add { role, .. },
        } => Some(role),
        Command::Miss(MissArgs { by, .. })
        | Command::Session {
            command: SessionCommand::Record { by, .. } | SessionCommand::Reset { by, .. },
        } => by.as_deref(),
        _ => None,
    }
}

/// Whether `command`, once it has run, changes what a dispatcher tick acts
/// on, so the dispatcher's wake is raised (pipeline.md, "Tick cadence").
/// A config reload raises it itself, from any caller.
pub(super) fn wakes_dispatcher(command: &Command) -> bool {
    matches!(
        command,
        Command::Claim(_)
            | Command::Unpark(_)
            | Command::Answer(_)
            | Command::Settle(_)
            | Command::Approve(_)
            | Command::Pause(_)
            | Command::Resume(_)
            | Command::Park {
                command: ParkCommand::Move { .. }
            }
            | Command::Ticket {
                command: TicketCommand::New(_)
                    | TicketCommand::Close(_)
                    | TicketCommand::Reopen(_)
                    | TicketCommand::Block(_)
                    | TicketCommand::Unblock(_)
            }
    )
}

/// Whether `command` does more than write the store, so it is refused while a
/// deploy is not confirmed (docs/design/worker.md, section 9a): its caller
/// gets a job or a token, or it writes to GitHub, changes which tokens live,
/// stops a job, collects a job's result, restarts workers or removes a build
/// cache, or replaces the push key's file. A store restored from before the
/// deploy would not know of any of it.
pub(super) fn needs_confirmed(command: &Command) -> bool {
    matches!(
        command,
        Command::Token {
            command: TokenCommand::Issue { .. }
                | TokenCommand::Rotate
                | TokenCommand::Revoke { .. }
        } | Command::GhToken(_)
            | Command::Run(_)
            | Command::Adopt(_)
            | Command::Export(ExportArgs {
                command: Some(_),
                ..
            })
            | Command::Ticket {
                command: TicketCommand::Return(_)
            }
            | Command::Job {
                command: JobCommand::Run { .. }
                    | JobCommand::Wait { .. }
                    | JobCommand::Kill { .. }
                    | JobCommand::Stop { .. }
                    | JobCommand::Retool { .. }
            }
            | Command::Restart {
                command: RestartCommand::Workers
            }
            | Command::Build(BuildCommand::Cache {
                command: CacheCommand::Clear { .. }
            })
            | Command::Role {
                command: RoleCommand::Remove { .. }
            }
            | Command::Lane {
                command: LaneCommand::Stop { .. }
            }
            | Command::Push {
                command: PushCommand::Rotate
            }
    )
}

/// What a command refused for `deploy` answers.
pub(in crate::service) fn deploying_text(deploy: &str) -> String {
    format!(
        "{deploy} is not finished, so nothing was done: try again once `yard deploy status` \
         shows it finished"
    )
}
