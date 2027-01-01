//! Executes commands against the store and their execution-only helpers.
//! Edit it for store command execution and direct execution dispatch.

use crate::ports::github::redact::RedactorConfig;

use super::*;

fn job_list(store: &Store, limit: u32) -> Result<Output, CliError> {
    let rows = store.machine_jobs(limit)?;
    let text = rows
        .iter()
        .map(|row| {
            format!(
                "job {} ({}): selected {}; actual {}; {}",
                row["job"],
                row["kind"].as_str().unwrap_or("unknown"),
                row["selected_host"].as_str().unwrap_or("unknown"),
                row["actual_host"].as_str().unwrap_or("unknown"),
                row["status"].as_str().unwrap_or("unknown")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    Output::new(rows, text)
}

/// Run a command and return what it prints. `stdin` is read only for a body
/// given as `-`.
pub(crate) fn execute(
    command: &Command,
    env: &Env<'_>,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    if let Some(when) = awaited_trigger(command) {
        let config = Arc::new(env.config.clone());
        conductor::check_ci_ended_add(env.store, &config, when, |repo, pr| {
            let _reading = reading("cli::check_ci_ended");
            Ok::<_, CliError>(Some(
                env.code_host
                    .fetch_pr(repo, pr)
                    .map_err(ConductorError::from)?,
            ))
        })?;
        conductor::check_main_green_add(&config, when, |repo, shas, counted| {
            Ok::<_, CliError>(
                conductor::main_since(env.code_host, repo, shas, counted)
                    .map_err(ConductorError::from)?,
            )
        })?;
        // A hold refuses a run wait itself, without reading GitHub.
        if matches!(command, Command::Commitment { .. }) {
            conductor::check_run_ended_add(&config, when, |repo, run| {
                Ok::<_, CliError>(
                    env.code_host
                        .workflow_run(repo, run)
                        .map_err(ConductorError::from)?,
                )
            })?;
            conductor::check_release_add::<_, CliError>(
                env.store,
                when,
                &conductor::PortReleases(env.code_host),
            )?;
        }
    }
    match command {
        Command::Run(RunArgs {
            ticket,
            host,
            holder,
        }) => run_pass(*ticket, host.as_deref(), holder.as_deref(), env),
        Command::Adopt(AdoptArgs {
            ticket,
            by,
            note,
            rewritten,
        }) => {
            let by = named(by)?;
            let rows = conductor::adopt(
                env.store,
                env.git,
                env.code_host,
                *ticket,
                by,
                note,
                *rewritten,
            )?;
            adopted(&rows, *rewritten)
        }
        Command::Import { command } => {
            import_command(command, env.store, env.config, env.code_host, stdin)
        }
        Command::Export(ExportArgs {
            command: Some(_), ..
        })
        | Command::Ticket {
            command: TicketCommand::Return(_),
        } => move_out(command, env.store, env.config, env.git, env.code_host),
        Command::Ticket {
            command: TicketCommand::Hold(args),
        } if args.reads_github() => hold_external(env.store, env.config, env.code_host, args),
        command => {
            let on_base = |repo: &str, path: &str| -> Result<bool, CliError> {
                Ok(env
                    .git
                    .exists_on_base(repo, path)
                    .map_err(ConductorError::from)?)
            };
            let made =
                execute_store_on(command, env.store, env.config, stdin, &|| Ok(()), &on_base)?;
            match command {
                Command::Ticket {
                    command: TicketCommand::New(new),
                } => with_issue(env.store, new, made, || file_issues(env, &new.repo)),
                // With no yardd, no queue holds a slot: the runner stops it.
                Command::Ticket {
                    command: TicketCommand::Place(place),
                } => {
                    end_superseded_checks(
                        env.store,
                        place.ticket,
                        &|_| false,
                        &|key| Ok(env.jobs.stop(key)?),
                        &|key, error| {
                            eprintln!("yard: stopping {}'s check {key}: {error}", place.ticket)
                        },
                    )?;
                    Ok(made)
                }
                _ => Ok(made),
            }
        }
    }
}

/// File the issues the repo's new tickets want, through the redactor, as
/// yardd's tick does.
fn file_issues(env: &Env<'_>, repo: &str) -> Result<(), String> {
    let store = env.store;
    let issued = move |word: &str| {
        !matches!(
            store.token_by_hash(&crate::service::actor::hash(word)),
            Ok(None)
        )
    };
    let redactor = Redactor::from_config(env.config, Box::new(issued));
    let github = Redacting {
        code_host: env.code_host,
        redactor: &redactor,
        failed: &|| store.remover_failed(),
    };
    let clean = |text: &str| github.clean(text);
    crate::sync::publish(store, env.config, &github, repo, &clean)
        .map_err(|error| error.to_string())
}

/// After `yard ticket new`: the ticket's issue is filed now, unless the
/// ticket is `--internal` or has one (`docs/design/move.md`, section 5).
/// `file` files the issues the repo wants. When it fails the ticket still
/// wants its issue, which yardd's next tick files, and the command says so
/// on stderr: the ticket exists, and a retry would make a second one.
pub(crate) fn with_issue(
    store: &Store,
    new: &NewArgs,
    made: Output,
    file: impl FnOnce() -> Result<(), String>,
) -> Result<Output, CliError> {
    if new.internal {
        return Ok(made);
    }
    let id: TicketId = serde_json::from_value(made.value["id"].clone())?;
    if store.ticket(id)?.github_issue.is_some() {
        return Ok(made);
    }
    let mut made = made;
    if let Err(error) = file() {
        made.notes.push(format!(
            "{id}: its issue is not filed yet ({error}); yardd files it on its next tick"
        ));
        return Ok(made);
    }
    let ticket = store.ticket(id)?;
    if ticket.github_issue.is_none() {
        made.notes.push(format!(
            "{id}: its issue is not filed yet; yardd files it on its next tick"
        ));
    }
    let (value, text) = filed_output(store, &ticket)?;
    Ok(Output {
        value,
        text,
        ..made
    })
}

/// `yard export github` and `yard ticket return` (move.md sections 6 and
/// 8), through `git` on the repo's clone and `github`.
pub(crate) fn move_out(
    command: &Command,
    store: &Store,
    config: &Config,
    git: &dyn Git,
    github: &dyn GitHub,
) -> Result<Output, CliError> {
    let report = match command {
        Command::Export(ExportArgs {
            command: Some(ExportCommand::Github { repo, .. }),
            ..
        }) => crate::export::github(store, config, git, github, repo)?,
        Command::Ticket {
            command: TicketCommand::Return(TicketReturnArgs { ticket, why, by }),
        } => crate::export::return_ticket(store, config, git, github, *ticket, why, named(by)?)?,
        _ => return Err(CliError::Usage("not an export or a return".to_string())),
    };
    let text = report.text.trim_end().to_string();
    Output::new(report, text)
}

/// `yard import github`. Park files come from the directory named, or, for
/// `--parks -`, from `stdin` as JSON `[[name, text], ...]`: what the client
/// sends yardd.
pub(crate) fn import_command(
    command: &ImportCommand,
    store: &Store,
    config: &Config,
    github: &dyn GitHub,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    let ImportCommand::Github {
        repo,
        parks,
        dry_run,
        by,
    } = command;
    if config
        .repos
        .get(repo)
        .is_some_and(|settings| settings.access_only)
    {
        return Err(CliError::Usage(format!("{repo} is access_only")));
    }
    let files: Vec<(String, String)> = match parks {
        None => Vec::new(),
        Some(path) if path.as_os_str() == "-" => {
            let mut text = String::new();
            stdin.read_to_string(&mut text).map_err(CliError::Body)?;
            serde_json::from_str(&text)?
        }
        Some(dir) => crate::import::read_park_dir(dir)?,
    };
    let report = crate::import::github(store, config, github, repo, &files, *dry_run, named(by)?)?;
    let text = report.text.trim_end().to_string();
    Output::new(report, text)
}

/// Run a command that needs only the store: every command but `run` and
/// yardd's own (pause, resume, status).
pub fn execute_store(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    execute_store_guarded(command, store, config, stdin, &|| Ok(()))
}

/// A check a write repeats inside its own transaction: yardd's table check,
/// for the rows that read the store.
pub(crate) type Guard<'a> = &'a dyn Fn() -> Result<(), String>;

/// [`execute_store`] for yardd. `unpark` and `ticket close`, whose rows in
/// the identities table depend on the ticket's record and claim, run `guard`
/// in the transaction that writes, so a record that changed after yardd
/// admitted the request refuses it.
pub(crate) fn execute_store_guarded(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
    guard: Guard<'_>,
) -> Result<Output, CliError> {
    let on_base = |_: &str, _: &str| -> Result<bool, CliError> {
        Err(CliError::Service(
            "--not-a-gap reads the base branch: run it through yardd or with --direct".to_string(),
        ))
    };
    execute_store_on(command, store, config, stdin, guard, &on_base)
}

/// Whether a path is a file on a repo's base branch, after a fetch
/// ([`crate::ports::git::Git::exists_on_base`]): what `yard unpark
/// --not-a-gap` asks of the document it names.
pub(crate) type OnBase<'a> = &'a dyn Fn(&str, &str) -> Result<bool, CliError>;

fn page_command(
    command: &PageCommand,
    store: &Store,
    stdin: &mut dyn Read,
) -> Result<Output, CliError> {
    match command {
        PageCommand::List => {
            let pages = store.live_pages()?;
            let text = match pages.is_empty() {
                true => "no named pages".to_string(),
                false => pages
                    .iter()
                    .map(|page| {
                        format!(
                            "{}  {}  revision {}  changed {} ago",
                            page.name,
                            page.role,
                            page.revision,
                            crate::store::age_words(store.now().0 - page.updated_at.0)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            return Output::new(pages, text);
        }
        PageCommand::Remove { name, by } => {
            let page = store.remove_live_page(name, named(by)?)?;
            let text = format!("page {} of {} removed", page.name, page.role);
            return Output::new(page, text);
        }
        PageCommand::Check { .. } | PageCommand::Fill { .. } | PageCommand::Put { .. } => {}
    }
    let mut text = String::new();
    stdin.read_to_string(&mut text).map_err(CliError::Body)?;
    let page = post_page::parse(text.as_bytes())?;
    if let PageCommand::Put { name, by, .. } = command {
        let kept = store.put_live_page(name, &text, named(by)?)?;
        let text = format!("page {} kept, revision {}", kept.name, kept.revision);
        return Output::new(kept, with_unlinked(text, &page));
    }
    if let PageCommand::Fill { .. } = command {
        let value = crate::pages::fill(&page, store).map_err(CliError::Service)?;
        let text = serde_json::to_string_pretty(&value)?;
        return Output::new(value, text);
    }
    let text = with_unlinked(crate::pages::plain_text(&page)?, &page);
    Output::new(json!({"text": text}), text)
}

/// `text`, then a line when charts or tables of `page` will not filter each other.
fn with_unlinked(text: String, page: &crate::pages::Page) -> String {
    match crate::pages::unlinked(page) {
        Some(line) => format!("{}\n{line}", text.trim_end()),
        None => text,
    }
}

/// The name of a command about GitHub that only yardd answers.
fn github_command(command: &Command) -> &'static str {
    match command {
        Command::Push { .. } => "push",
        Command::GhToken(_) => "gh-token",
        Command::Gh(_) => "gh",
        _ => "repo look",
    }
}

/// [`execute_store_guarded`] with `on_base`, the git read `yard unpark
/// --not-a-gap` needs.
pub(crate) fn execute_store_on(
    command: &Command,
    store: &Store,
    config: &Config,
    stdin: &mut dyn Read,
    guard: Guard<'_>,
    on_base: OnBase<'_>,
) -> Result<Output, CliError> {
    match command {
        Command::Guide { topic } => guide::show(topic.as_deref()),
        Command::Job {
            command: JobCommand::List { limit },
        } => job_list(store, *limit),
        Command::Page { command } => page_command(command, store, stdin),
        Command::Ticket { command } => ticket_command(command, store, config, stdin, guard),
        Command::Commitment { command } => commitment_command(command, store, config),
        Command::Lesson { command } => lessons::lesson_command(command, store, config),
        Command::Archive { command } => archive::archive_command(command, store),
        Command::Miss(MissArgs {
            post,
            kind,
            why,
            by,
        }) => lessons::miss(store, *post, kind, named(by)?, why),
        Command::Session { command } => lessons::session_command(command, store),
        Command::File { command } => file::file_command(command, store, config, stdin),
        Command::Journal { command } => journal::journal_command(command, store),
        Command::Shelf { command } => shelf::shelf_command(command, store, config),
        Command::Report { command } => report::report_command(command, store, config, stdin),
        Command::Entry { command } => entry::entry_command(command, store, config, stdin),
        Command::Ledger { command } => ledger::ledger_command(command, store),
        Command::Search(SearchArgs {
            words,
            kind,
            role,
            ticket,
            since,
            limit,
        }) => {
            let filter = crate::store::SearchFilter {
                kind: kind.clone(),
                role: role.clone(),
                ticket: *ticket,
                since: since.map(|span| Timestamp(store.now().0.saturating_sub(span))),
                limit: *limit,
            };
            search::search(store, &words.join(" "), &filter)
        }
        Command::Query(QueryArgs {
            select,
            schema,
            full,
        }) => search::query(store, select.as_deref(), *schema, *full),
        Command::Find(args) => find::stored(store, &find::known(config), args),
        Command::Skill { command } => {
            super::skill::skill_command(command, config, store.now(), None, None)
        }
        Command::Activation {
            command: ActivationCommand::Restore,
        } => restore_command(store, config, stdin),
        Command::Activation { command } => activation_command(command, store, config),
        Command::Improve {
            command: ImproveCommand::Inputs { role, input },
        } => {
            let text = crate::improve::input_text(store, role, input).map_err(CliError::Usage)?;
            Output::raw(json!({ "role": role, "input": input, "text": text }), text)
        }
        Command::Job {
            command: JobCommand::Stop { .. },
        } => Err(CliError::NeedsService("job stop")),
        Command::Job {
            command: JobCommand::End { .. },
        } => Err(CliError::NeedsService("job end")),
        Command::Job { .. } => Err(CliError::NeedsService("job")),
        Command::Build(BuildCommand::Slot { .. }) => Err(CliError::NeedsService("slot")),
        Command::Build(BuildCommand::Cache { .. }) => Err(CliError::NeedsService("cache clear")),
        Command::Backup { .. } => Err(CliError::NeedsService("backup now")),
        Command::State {
            command: StateCommand::Check,
        } => state_check(store),
        Command::State {
            command: StateCommand::Rebuild { .. },
        } => Err(CliError::NeedsService("state rebuild")),
        Command::Tools { .. } => Err(CliError::NeedsService("tools deploy")),
        Command::Deploy { .. } => Err(CliError::NeedsService("deploy")),
        Command::Host {
            command: HostCommand::Resume { host, step, by },
        } => host_resume(store, host, step, by.as_deref().unwrap_or("admin")),
        Command::Host { .. } => Err(CliError::NeedsService("host forget")),
        Command::Review { .. } => Err(CliError::NeedsService("review trust-on")),
        Command::Config { .. } => Err(CliError::NeedsService("config reload")),
        Command::Restart { .. } => Err(CliError::NeedsService("restart")),
        Command::Lane { .. } => Err(CliError::NeedsService("lane stop")),
        Command::Claim(ClaimArgs {
            ticket,
            holder,
            lease_secs,
        }) => {
            let holder = holder
                .as_deref()
                .ok_or_else(|| CliError::Usage("give --holder".to_string()))?;
            let claim = store.claim(*ticket, holder, Duration::from_secs(*lease_secs))?;
            let text = format!(
                "{} claimed by {} until {}",
                claim.ticket, claim.holder, claim.expires_at.0
            );
            Output::new(claim, text)
        }
        Command::Run(_) => Err(CliError::NeedsService("run")),
        Command::Adopt(_) => Err(CliError::NeedsService("adopt")),
        Command::Import { .. } => Err(CliError::NeedsService("import")),
        Command::Export(ExportArgs {
            topic: Some(topic), ..
        }) => export_topic(store, *topic),
        Command::Export(ExportArgs { command: None, .. }) => Err(CliError::Usage(
            "yard export takes a subcommand or --topic".to_string(),
        )),
        Command::Export(_) => Err(CliError::NeedsService("export")),
        Command::Pause(_) => Err(CliError::NeedsService("pause")),
        Command::Resume(_) => Err(CliError::NeedsService("resume")),
        Command::Caps(_) => Err(CliError::NeedsService("caps")),
        Command::Set(_) | Command::Settings => {
            settings_command(command, store, config, crate::store::ADMIN)
        }
        Command::Status(StatusArgs {
            note: Some(repo),
            by,
            ..
        }) => {
            let id = store.note_status(repo, named(by)?)?;
            let preparation = store.is_status_prep(id)?;
            let text = match preparation {
                true => format!(
                    "A-{id}, the preparation run: {repo}'s status note follows when it ends"
                ),
                false => format!("A-{id}"),
            };
            Output::new(
                json!({ "activation": id, "repo": repo, "preparation": preparation }),
                text,
            )
        }
        Command::Status(StatusArgs {
            role: Some(role),
            doing,
            waiting,
            ..
        }) => {
            let status = store.set_role_status(
                &config.role_names(),
                role,
                doing.as_deref().unwrap_or_default(),
                waiting,
            )?;
            let text = format!("{}: {}", status.name, status.doing);
            Output::new(status, text)
        }
        Command::Status(_) => Err(CliError::NeedsService("status")),
        Command::Token { .. } => Err(CliError::NeedsService("token")),
        Command::Owner { .. } => Err(CliError::NeedsService("owner")),
        Command::Push { .. } | Command::GhToken(_) | Command::Gh(_) | Command::Repo { .. } => {
            Err(CliError::NeedsService(github_command(command)))
        }
        Command::Credential(_) => Err(CliError::Usage(
            "credential is git's helper and runs in the client".to_string(),
        )),
        Command::Pipeline { command } => pipeline_command(command, Some(store), Some(config)),
        Command::Card(CardArgs {
            command: CardCommand::Withdraw { id, by, why },
        }) => {
            let post = store.withdraw_question(*id, named(by)?, why)?;
            let text = post.id.to_string();
            Output::new(post, text)
        }
        Command::Card(CardArgs { command }) => card_command(command),
        Command::Waits(WaitsArgs { days }) => waits(store, *days),
        Command::Stats { command } => stats::stats_command(command, store, config),
        Command::Flake {
            command: FlakeCommand::List,
        } => flake_list(store),
        Command::Check {
            command: CheckCommand::Forget { ticket },
        } => {
            let forgotten = store.forget_receipts(*ticket)?;
            let text = format!("{ticket}: {forgotten} check receipts deleted");
            Output::new(
                serde_json::json!({"ticket": ticket, "forgotten": forgotten}),
                text,
            )
        }
        Command::Edit(args) => post_edits::edit(store, config, args, stdin),
        Command::Outside { command } => outside::execute(command, store, config, stdin),
        Command::Post(post) => {
            let result = post_command(command, store, config, stdin);
            guide::post_result_store(post.kind, result)
        }
        Command::Read(ReadArgs { .. }) => read_command(command, store),
        Command::React(ReactArgs {
            post,
            emoji,
            from,
            remove,
        }) => {
            let (done, word) = match remove {
                true => (store.unreact(*post, from, emoji), "removed"),
                false => (store.react(*post, from, emoji), "reacted"),
            };
            done?;
            Output::new(
                serde_json::json!({ "post": post, "emoji": emoji, "by": from, "removed": remove }),
                format!("{word} {emoji} on {post}"),
            )
        }
        Command::Resolve(ResolveArgs { id, by, text, seen }) => {
            let post = match store.resolve_topic_seen(*id, by, text.as_deref(), *seen) {
                Err(StoreError::Stale {
                    seen,
                    newest,
                    newer,
                }) => return stale_output(store, seen, newest, &newer),
                resolved => resolved?,
            };
            let text = post.id.to_string();
            Output::new(post, text)
        }
        Command::Alert {
            command: AlertCommand::Hand { post, why, by },
        } => {
            let by = by
                .as_deref()
                .ok_or_else(|| CliError::Usage("--by names the role handing it on".into()))?;
            let card = store.hand_alert(*post, by, why)?;
            let text = card.id.to_string();
            Output::new(card, text)
        }
        Command::Work {
            command:
                WorkCommand::Open {
                    name,
                    slug,
                    scope,
                    answers,
                    no_answers: _,
                    by,
                },
        } => {
            let work = store.joined(|| {
                let mut work = store.open_work(&NewWork {
                    slug: slug.clone(),
                    name: name.clone(),
                    scope: scope.clone(),
                    keeper: None,
                    by: named(by)?.to_string(),
                })?;
                if let Some(role) = answers {
                    work = store
                        .edit_work(
                            &work.slug,
                            &crate::store::WorkEdit {
                                answers: Some(Some(role.clone())),
                                ..Default::default()
                            },
                            named(by)?,
                        )?
                        .work;
                }
                Ok::<_, CliError>(work)
            })?;
            let text = work.slug.clone();
            Output::new(work, text)
        }
        Command::Work {
            command: command @ WorkCommand::Edit { .. },
        } => works::edit(command, store),
        Command::Role {
            command:
                RoleCommand::Mark {
                    role,
                    glyph,
                    colour,
                    list,
                    by,
                },
        } => role_mark(
            store,
            config,
            role.as_deref().or(by.as_deref()),
            glyph.as_deref(),
            colour.as_deref(),
            *list,
            by.as_deref(),
        ),
        Command::Role {
            command:
                RoleCommand::Picture {
                    file,
                    clear,
                    small,
                    by,
                },
        } => role_picture(
            store,
            config,
            file.as_deref(),
            (*clear, *small),
            by.as_deref(),
            stdin,
        ),
        Command::Role {
            command: RoleCommand::Name { text, clear, by },
        } => roles::role_name(store, config, text.as_deref(), *clear, by.as_deref()),
        Command::Role { command } => roles::role_rest(command, store, config),
        Command::Work {
            command: command @ (WorkCommand::Hide { slug, by } | WorkCommand::Show { slug, by }),
        } => {
            let hide = matches!(command, WorkCommand::Hide { .. });
            let work = store.set_hidden(slug, hide, named(by)?)?;
            let text = format!(
                "{} {}",
                work.slug,
                if work.hidden { "hidden" } else { "shown" }
            );
            Output::new(work, text)
        }
        Command::Work {
            command: WorkCommand::List,
        } => {
            let works = store.works()?;
            let text = works
                .iter()
                .map(|work| {
                    format!(
                        "{}\tcurrent\t{}\t{}",
                        work.slug,
                        work.open,
                        escape(&work.name)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Output::new(works, text)
        }
        Command::Topic {
            command:
                TopicCommand::Place {
                    topic,
                    work,
                    general,
                    by,
                },
        } => {
            // The socket skips clap's `required_unless_present` and
            // `conflicts_with`, so check the destination here.
            if work.is_some() == *general {
                return Err(CliError::Usage(format!(
                    "place needs exactly one of work and general: work is {}, general is {general}",
                    if work.is_some() { "set" } else { "unset" }
                )));
            }
            let event = store.place_topic(*topic, work.as_deref(), named(by)?)?;
            let text = event.body.clone();
            Output::new(event, text)
        }
        Command::Topic {
            command: TopicCommand::List { between, before },
        } => topic_list::topic_list(store, config, between, *before),
        Command::Topic {
            command: TopicCommand::Rename { topic, title, by },
        } => {
            let event = store.rename_topic(*topic, named(by)?, title)?;
            let text = event.body.clone();
            Output::new(event, text)
        }
        Command::Topic {
            command:
                TopicCommand::Attach {
                    topic,
                    new,
                    to,
                    kind,
                    text,
                    by,
                },
        } => {
            let by = named(by)?;
            let root = match (topic, new, to, text) {
                (None, true, Some(to), Some(text)) => {
                    let new = NewPost {
                        sender: by.to_string(),
                        addressee: Some(to.clone()),
                        kind: *kind,
                        ticket: None,
                        reply_to: None,
                        body: text.clone(),
                    };
                    store.open_attached(&new)?.id
                }
                (Some(topic), false, _, _) => store.attach_topic(*topic, by)?,
                // The socket skips clap's checks.
                _ => {
                    return Err(CliError::Usage(
                        "attach needs a topic, or --new with --to and --text".to_string(),
                    ));
                }
            };
            Output::new(
                json!({ "topic": root, "role": by }),
                format!("topic {root} attached to {by}"),
            )
        }
        Command::Topic {
            command: TopicCommand::Pass { post, why },
        } => {
            let pass = store.pass_post(*post, why)?;
            let mut text = format!("passed post {}: {}", pass.post, pass.why);
            if let Some(topic) = pass.unsubscribe {
                text += &format!(
                    "\nIf this thread is not yours to follow: yard topic unsubscribe {topic}"
                );
            }
            Output::new(pass, text)
        }
        Command::Topic {
            command: TopicCommand::Subscribe { topic, by },
        } => {
            let by = named(by)?;
            let root = store.subscribe_topic(*topic, by)?;
            Output::new(
                json!({ "topic": root, "name": by, "subscribed": true }),
                format!("{by} subscribed to topic {root}"),
            )
        }
        Command::Topic {
            command: TopicCommand::Unsubscribe { topic, by },
        } => {
            let by = named(by)?;
            let root = store.unsubscribe_topic(*topic, by)?;
            Output::new(
                json!({ "topic": root, "name": by, "subscribed": false }),
                format!("{by} unsubscribed from topic {root}"),
            )
        }
        Command::Topic {
            command: TopicCommand::Detach { topic, by },
        } => {
            let by = named(by)?;
            let root = store.detach_topic(*topic, by)?;
            Output::new(
                json!({ "topic": root, "role": by }),
                format!("topic {root} detached"),
            )
        }
        Command::Wait(WaitArgs {
            for_name,
            after,
            timeout,
        }) => wait_output(
            store,
            &Pace::real(),
            for_name,
            *after,
            *timeout,
            &mut || false,
        ),
        Command::Note(NoteArgs {
            ticket,
            text,
            replaces,
            by,
        }) => {
            let post = store.note(*ticket, named(by)?, text, *replaces)?;
            let text = post.id.to_string();
            Output::new(post, text)
        }
        Command::Park {
            command:
                ParkCommand::Move {
                    ticket,
                    to,
                    ruling,
                    by,
                },
        } => {
            let by = named(by)?;
            ruling_given(config, by, "park move", ruling.is_some())?;
            let row = store.move_park(*ticket, to, by, ruling.as_deref(), guard)?;
            let mut text = event_line(&row);
            if let Some(trigger) = row.payload["dropped_until"].as_str() {
                let trigger = crate::store::shown_trigger(trigger);
                text +=
                    &format!("\nthe stop's `--until {trigger}` is dropped: the new taker decides");
            }
            Output::new(row, text)
        }
        // The bundle is written by the runner on the ticket's host, which
        // only yardd reaches.
        Command::Park {
            command: ParkCommand::Bundle { .. } | ParkCommand::CorrectDenial { .. },
        } => Err(CliError::NeedsService("park bundle or correct-denial")),
        Command::Unpark(UnparkArgs {
            ticket,
            by,
            overrides: true,
            decision,
            ran,
            ran_as,
            ..
        }) => {
            check_unpark_flags(command)?;
            // The decision it runs under is the reason.
            ruling_given(config, named(by)?, "unpark", decision.is_some())?;
            // yardd reads the pushed commits before it calls here; a store
            // run alone cannot, and so refuses a push recorded as run.
            let pushed = Err("only yardd reads a worktree's commits".to_string());
            unpark_override(
                store,
                config,
                (*ticket, named(by)?),
                (decision, ran_as.as_deref(), None),
                *ran,
                &pushed,
                guard,
            )
        }
        Command::Unpark(UnparkArgs { model: Some(_), .. }) => {
            unpark_to_model(command, store, config, stdin, guard)
        }
        Command::Unpark(UnparkArgs { .. }) => {
            unpark_command(command, store, config, stdin, (guard, on_base))
        }
        Command::Diagnose {
            command: DiagnoseCommand::Again { ticket, by },
        } => {
            let by = named(by)?;
            let again = Event::DiagnoseAgain { by: by.to_string() }.to_row()?;
            let unparked = (crate::dispatcher::UNPARKED.to_string(), json!({ "by": by }));
            let check = || {
                guard()?;
                diagnose_again_refusal(store, config, *ticket)
            };
            let rows = store.append_events_checked(*ticket, check, &[again, unparked])?;
            let text = format!(
                "{ticket} diagnoses again on the deep list; {}",
                rows.iter().map(event_line).collect::<Vec<_>>().join("; ")
            );
            Output::new(rows, text)
        }
        Command::Events(EventsArgs { ticket }) => {
            let events = store.ticket_events_after(*ticket, 0)?;
            let text = events.iter().map(event_line).collect::<Vec<_>>().join("\n");
            Output::new(events, text)
        }
        Command::Approve(ApproveArgs { ticket, head, by }) => {
            approve(store, config, *ticket, head, named(by)?)
        }
        Command::Ack(AckArgs { ticket, by }) => {
            let by = named(by)?.to_string();
            let event = Event::RoundsAcknowledged { by }.to_row()?;
            let current = Some(store.ticket(*ticket)?)
                .map(|row| config.shape(&row).pipeline.rounds_limit().max_round);
            let check = || {
                // This guard considers the last park even if a spend stop follows it.
                let rows = store
                    .newest_named(
                        *ticket,
                        &["parked", "unparked", "close.requested"],
                        i64::MAX,
                    )
                    .map_err(|error| error.to_string())?;
                crate::store::past_max_round_refusal(*ticket, &rows, current)
            };
            let row = store
                .append_events_checked(*ticket, check, &[event])?
                .remove(0);
            let text = event_line(&row);
            Output::new(row, text)
        }
        Command::Decision {
            command: DecisionCommand::Record { .. },
        } => decision_record(command, store, config),
        Command::Decision {
            command: DecisionCommand::Use { id, did, by },
        } => {
            let by = named(by)?;
            let done = store.use_decision(id, by, did)?;
            let text = format!("{} used by {by}: {}", done.decision, done.state.word());
            Output::new(done, text)
        }
        Command::Milestone {
            command:
                MilestoneCommand::Rank {
                    name,
                    n,
                    why,
                    repo,
                    by,
                },
        } => {
            let by = named(by)?;
            let ranked = store.rank_milestone(
                repo.as_deref(),
                name,
                *n,
                by,
                why.as_deref().unwrap_or(""),
            )?;
            let text = format!(
                "{} in {} moved from {} to {}",
                ranked.name, ranked.repo, ranked.from, ranked.to
            );
            Output::new(ranked, text)
        }
        Command::Milestone {
            command: MilestoneCommand::List { repo, all },
        } => milestones_direct(store, config, repo.as_deref(), *all),
        Command::Decision {
            command: DecisionCommand::End { id, why, by },
        } => {
            let by = named(by)?;
            let done = store.end_decision(id, by, why)?;
            let text = format!("{} ended", done.decision);
            Output::new(done, text)
        }
        Command::Answer(AnswerArgs { .. }) => answer_command(command, store, config, stdin),
        Command::Settle(_) => settle_command(command, store, config),
        Command::Finding { .. } => finding::finding_command(command, store),
    }
}

/// `milestone list` with no service: no dispatcher runs, so the sets a share
/// counts over are empty (order.md section 3).
fn milestones_direct(
    store: &Store,
    config: &Config,
    repo: Option<&str>,
    all: bool,
) -> Result<Output, CliError> {
    let none = BTreeSet::new();
    let config = crate::settings::in_force(config, store)?;
    let shares = Shares::count(store, &config, &none, &none)?;
    milestones_shared(store, repo, &shares, all)
}

/// `yard approve`: record `second_review.approved` by `by` for `head`, when
/// `by` is the ticket's repo's `second_review.role` or admin and `head` the ticket's
/// current head, pushed, read in the transaction that writes.
fn approve(
    store: &Store,
    config: &Config,
    ticket: TicketId,
    head: &str,
    by: &str,
) -> Result<Output, CliError> {
    let repo = store.ticket(ticket)?.repo;
    let Some(second) = config
        .repos
        .get(&repo)
        .and_then(|repo| repo.second_review.as_ref())
    else {
        return Err(CliError::Service(format!(
            "{repo} sets no second_review: no approval is asked for"
        )));
    };
    // Admin passes every role check (identities.md, section 1): on the Mac
    // every role session reaches yardd as admin.
    if by != second.role && by != crate::store::ADMIN {
        return Err(CliError::Service(format!(
            "{by} is not {repo}'s second_review role: only {} approves",
            second.role
        )));
    }
    let head = crate::types::CommitSha(head.trim().to_string());
    let check = || {
        // Preserve the lenient interpretation of unreadable event records.
        let facts = crate::store::event_read::lenient_facts(store, ticket)
            .map_err(|error| error.to_string())?;
        match (facts.head, facts.pushed) {
            (Some(current), _) if current != head => Err(format!(
                "{head} is not {ticket}'s head: its current head is {current}"
            )),
            (Some(_), Some(pushed)) if pushed == head => Ok(()),
            (Some(_), _) => Err(format!("{head} is not pushed yet: push it, then approve")),
            (None, _) => Err(format!("{ticket} has no head to approve")),
        }
    };
    let event = Event::SecondReviewApproved {
        role: by.to_string(),
        head: head.clone(),
    };
    let rows = store.append_events_checked(ticket, check, &[event.to_row()?])?;
    // The alert that woke the role is settled by the approval (t-1158).
    store.resolve_second_review_of(ticket, &head.0, &format!("{by} approved {head}"))?;
    let text = rows.iter().map(event_line).collect::<Vec<_>>().join("\n");
    Output::new(rows, text)
}

/// `yard state check`: exit 1 when a ticket differs.
fn state_check(store: &Store) -> Result<Output, CliError> {
    let check = store.check_states(None, &|| false)?;
    let differs: Vec<_> = check
        .differs
        .iter()
        .map(|differs| json!({ "ticket": differs.ticket, "why": differs.why }))
        .collect();
    let mut text = format!(
        "{} open tickets checked, {} differ",
        check.checked,
        differs.len()
    );
    for differs in &check.differs {
        text.push_str(&format!("\n{}: {}", differs.ticket, differs.why));
    }
    let code = u8::from(!differs.is_empty());
    let mut output = Output::new(
        json!({ "checked": check.checked, "differs": differs }),
        text,
    )?;
    output.code = code;
    Ok(output)
}
