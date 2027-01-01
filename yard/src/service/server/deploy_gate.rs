//! The exhaustive accepted list during an unconfirmed deploy (worker.md 9a).
//! Edit when a command is added or its read/write behaviour changes.

use crate::cli::Command;

/// The commands accepted before a deploy is kept. Every command and every
/// subcommand is named: adding one requires an explicit decision here.
/// Deploy records and posts to the chief are written internally, not through
/// this socket. Reads that normally mark delivery must skip that mark.
pub(super) fn needs_confirmed(command: &Command) -> bool {
    use crate::cli::*;
    let accepted = match command {
        Command::Events(_)
        | Command::Read(_)
        | Command::Wait(_)
        | Command::Settings
        | Command::Search(_)
        | Command::Query(_)
        | Command::Waits(_)
        | Command::Guide { .. }
        | Command::Repo { .. }
        | Command::Credential(_) => true,
        Command::Status(args) => args.role.is_none() && args.note.is_none(),
        Command::Page { command } => match command {
            PageCommand::Check { .. } | PageCommand::Fill { .. } | PageCommand::List => true,
            PageCommand::Put { .. } | PageCommand::Remove { .. } => false,
        },
        Command::Pipeline { command } => match command {
            PipelineCommand::Show { .. } | PipelineCommand::Check { .. } => true,
        },
        Command::Ticket { command } => match command {
            TicketCommand::Show(_)
            | TicketCommand::Template(_)
            | TicketCommand::List(_)
            | TicketCommand::Ready => true,
            TicketCommand::New(_)
            | TicketCommand::Label(_)
            | TicketCommand::Milestone(_)
            | TicketCommand::Hold(_)
            | TicketCommand::Capture(_)
            | TicketCommand::Place(_)
            | TicketCommand::Return(_)
            | TicketCommand::Close(_)
            | TicketCommand::Reopen(_)
            | TicketCommand::Tier(_)
            | TicketCommand::Edit(_)
            | TicketCommand::Priority(_)
            | TicketCommand::FixesMain(_)
            | TicketCommand::Mark(_)
            | TicketCommand::Block(_)
            | TicketCommand::Unblock(_) => false,
        },
        Command::Milestone { command } => match command {
            MilestoneCommand::List { .. } => true,
            MilestoneCommand::Rank { .. } => false,
        },
        Command::Work { command } => match command {
            WorkCommand::List => true,
            WorkCommand::Open { .. }
            | WorkCommand::Edit { .. }
            | WorkCommand::Hide { .. }
            | WorkCommand::Show { .. } => false,
        },
        Command::Topic { command } => match command {
            TopicCommand::List { .. } => true,
            TopicCommand::Place { .. }
            | TopicCommand::Rename { .. }
            | TopicCommand::Attach { .. }
            | TopicCommand::Detach { .. }
            | TopicCommand::Pass { .. }
            | TopicCommand::Subscribe { .. }
            | TopicCommand::Unsubscribe { .. } => false,
        },
        Command::File { command } => match command {
            FileCommand::Get { .. } | FileCommand::Read { .. } => true,
            FileCommand::Rm { .. }
            | FileCommand::Purge { .. }
            | FileCommand::Begin { .. }
            | FileCommand::Chunk { .. }
            | FileCommand::End { .. } => false,
        },
        Command::Token { command } => match command {
            TokenCommand::List => true,
            TokenCommand::Issue { .. } | TokenCommand::Rotate | TokenCommand::Revoke { .. } => {
                false
            }
        },
        Command::Owner { command } => match command {
            OwnerCommand::List => true,
            OwnerCommand::Enroll { .. } | OwnerCommand::Revoke { .. } => false,
        },
        Command::Commitment { command } => match command {
            CommitmentCommand::List { .. } => true,
            CommitmentCommand::Add { .. }
            | CommitmentCommand::Mark { .. }
            | CommitmentCommand::Done { .. }
            | CommitmentCommand::Drop { .. } => false,
        },
        Command::Lesson { command } => match command {
            LessonCommand::List { .. } => true,
            LessonCommand::Add { .. }
            | LessonCommand::Rescope { .. }
            | LessonCommand::Retire { .. } => false,
        },
        Command::Session { command } => match command {
            SessionCommand::List { .. }
            | SessionCommand::Show { .. }
            | SessionCommand::Search { .. } => true,
            SessionCommand::Record { .. } | SessionCommand::Reset { .. } => false,
        },
        Command::Journal { command } => match command {
            JournalCommand::List { .. } | JournalCommand::Show { .. } => true,
            JournalCommand::Add { .. } => false,
        },
        Command::Entry { command } => match command {
            EntryCommand::Show { .. }
            | EntryCommand::List { .. }
            | EntryCommand::History { .. } => true,
            EntryCommand::Set { .. } | EntryCommand::End { .. } => false,
        },
        Command::Shelf { command } => match command {
            ShelfCommand::Ls { .. } => true,
            ShelfCommand::Put { .. }
            | ShelfCommand::Pin { .. }
            | ShelfCommand::Unpin { .. }
            | ShelfCommand::Rm { .. } => false,
        },
        Command::Activation { command } => match command {
            ActivationCommand::Brief { .. }
            | ActivationCommand::List { .. }
            | ActivationCommand::Show { .. }
            | ActivationCommand::Cost { .. }
            | ActivationCommand::CompactNote
            | ActivationCommand::Restore => true,
            ActivationCommand::Resume { .. }
            | ActivationCommand::Start { .. }
            | ActivationCommand::Stop { .. }
            | ActivationCommand::HandUp { .. }
            | ActivationCommand::End { .. }
            | ActivationCommand::Restored { .. } => false,
        },
        Command::Improve { command } => match command {
            ImproveCommand::Inputs { .. } => true,
        },
        Command::Ledger { command } => match command {
            LedgerCommand::List { .. } => true,
            LedgerCommand::Measure { .. } | LedgerCommand::Outcome { .. } => false,
        },
        Command::Job { command } => match command {
            JobCommand::List { .. }
            | JobCommand::Log { .. }
            | JobCommand::Show { .. }
            | JobCommand::Output { .. } => true,
            JobCommand::Stop { .. }
            | JobCommand::Retool { .. }
            | JobCommand::End { .. }
            | JobCommand::Run { .. }
            | JobCommand::Wait { .. }
            | JobCommand::Kill { .. } => false,
        },
        Command::Deploy { command } => match command {
            DeployCommand::Status | DeployCommand::Stop | DeployCommand::Pick { .. } => true,
            DeployCommand::Start { .. } | DeployCommand::Rollback { .. } => false,
        },
        Command::Config { command } => match command {
            ConfigCommand::Check { .. } => true,
            ConfigCommand::Reload => false,
        },
        Command::Export(args) => match &args.command {
            None => true,
            Some(ExportCommand::Github { .. }) => false,
        },
        Command::Archive { command } => match command {
            ArchiveCommand::Search { .. } | ArchiveCommand::Show { .. } => true,
        },
        Command::Card(args) => match &args.command {
            CardCommand::Check { .. } => true,
            CardCommand::Withdraw { .. } => false,
        },
        Command::Flake { command } => match command {
            FlakeCommand::List => true,
        },
        Command::Stats { command } => match command {
            StatsCommand::Pipeline { .. } | StatsCommand::Speed => true,
        },
        Command::Claim(_)
        | Command::Run(_)
        | Command::Ack(_)
        | Command::Approve(_)
        | Command::Unpark(_)
        | Command::Note(_)
        | Command::Adopt(_)
        | Command::Answer(_)
        | Command::Settle(_)
        | Command::Outside { .. }
        | Command::Post(_)
        | Command::Edit(_)
        | Command::Resolve(_)
        | Command::React(_)
        | Command::Pause(_)
        | Command::Resume(_)
        | Command::Caps(_)
        | Command::Set(_)
        | Command::Miss(_)
        | Command::GhToken(_)
        | Command::Gh(_) => false,
        Command::Find(args) => args.only_reads(),
        Command::Skill { .. } => true,
        Command::Decision { command } => match command {
            DecisionCommand::Record { .. }
            | DecisionCommand::Use { .. }
            | DecisionCommand::End { .. } => false,
        },
        Command::Park { command } => match command {
            ParkCommand::Bundle { .. }
            | ParkCommand::Move { .. }
            | ParkCommand::CorrectDenial { .. } => false,
        },
        Command::Diagnose { command } => match command {
            DiagnoseCommand::Again { .. } => false,
        },
        Command::Finding { command } => match command {
            FindingCommand::Cause { .. } => false,
        },
        Command::Role { command } => match command {
            RoleCommand::List | RoleCommand::Show { .. } => true,
            RoleCommand::Mark {
                glyph,
                colour,
                list,
                ..
            } => *list || (glyph.is_none() && colour.is_none()),
            RoleCommand::Picture { .. }
            | RoleCommand::Name { .. }
            | RoleCommand::Add { .. }
            | RoleCommand::Remove { .. }
            | RoleCommand::Host { .. }
            | RoleCommand::Move { .. } => false,
            RoleCommand::Charter { command } => match command {
                CharterCommand::Apply { .. } => false,
            },
        },
        Command::Push { command } => match command {
            PushCommand::Rotate => false,
        },
        Command::Report { command } => match command {
            ReportCommand::Write { .. } => false,
        },
        Command::Build(command) => match command {
            BuildCommand::Cache { command } => match command {
                CacheCommand::Clear { .. } => false,
            },
            BuildCommand::Slot { command } => match command {
                SlotCommand::Run { .. }
                | SlotCommand::Take { .. }
                | SlotCommand::Waited { .. }
                | SlotCommand::Claim { .. }
                | SlotCommand::Free { .. } => false,
            },
        },
        Command::Backup { command } => match command {
            BackupCommand::Now => false,
        },
        Command::State { command } => match command {
            StateCommand::Check => true,
            StateCommand::Rebuild { .. } => false,
        },
        Command::Tools { command } => match command {
            ToolsCommand::Deploy { .. } => false,
        },
        Command::Host { command } => match command {
            HostCommand::Forget { .. }
            | HostCommand::Resume { .. }
            | HostCommand::Rent { .. }
            | HostCommand::Sleep { .. }
            | HostCommand::Delete { .. }
            | HostCommand::List => false,
        },
        Command::Alert { command } => match command {
            AlertCommand::Hand { .. } => false,
        },
        Command::Review { command } => match command {
            ReviewCommand::TrustOn | ReviewCommand::AutoMerge => false,
        },
        Command::Restart { command } => match command {
            RestartCommand::Role { .. } | RestartCommand::Workers => false,
        },
        Command::Lane { command } => match command {
            LaneCommand::Stop { .. } => false,
        },
        Command::Import { command } => match command {
            ImportCommand::Github { .. } => false,
        },
        Command::Check { command } => match command {
            CheckCommand::Forget { .. } => false,
        },
    };
    !accepted
}
