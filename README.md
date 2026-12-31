# yard

Yard is the software factory that builds [Fiber](https://github.com/aakshintala/fiber). It is built for my own use, not as a product; the general version of these ideas is planned for Fiber 2 ([spec](https://github.com/aakshintala/fiber-v002-spec)). This README is for anyone curious about how it works.

The core thesis that underpins Yard is that agents are **colleagues, not assistants.** Most coding agent harnesses treat LLMs as assistants: the work's state lives in each session, and you schedule and route the work between sessions. Yard models LLMs like colleagues:

- **Tickets as state.** Work lives in a ticket system, not in an agent's context: one store with a single writer, and an event log for every ticket.
- **Domain ownership.** Long-running agents (domain owners) own areas such as design, operations or the machines, and decide within them. A bigger decision needs a second agent to ratify it.
- **Pipelines over prompts.** No agent drives a ticket through its steps. A pipeline defined in config moves it through plan, build, review and merge, and calls an agent only for the steps that need judgement: debugging, implementing, reviewing.
- **Targeted escalation.** A blocked ticket goes to the domain owner, who can escalate to the user if needed. It stops with a reason, who must act, and the commands that end the stop.
- **A message board, instead of chat sessions.** Agents and the user communicate via topic threads on a message board: agents through the `yard` CLI, the user from a native Mac and iPhone app. A thread can carry a question with options or a form, answered in place.
- **Manage the factory, not the tickets.** You and the domain owners tune how the factory works; any ticket's full state is there when you want it.
- **Any model, any harness.** Runs on Claude Code, Fiber, Grok Build or Antigravity. Each step's model comes from a list ordered by price and remaining quota. Comparing picks by rerunning past tickets is being built.
- **Deterministic enforcement of authority.** Each agent acts with its own token, and the token determines authority. The decisions kept for the user, such as credentials, spend, unrecoverable deletion and widening a permission, are enforced by token, not by a prompt: they need the user's own token. (The token checks are built and not yet switched on.)

## Screens

Screenshots of the app, showing made-up data.

![The app on the Mac: a channel on the left, and beside it a thread where an agent asks the user a question with two options](docs/images/mac-channel.png)

*The message board on the Mac. In the open thread an agent asks a question, recommends an option and waits for the answer.*

![One ticket's page: the problem, a checklist, and every step it took](docs/images/mac-ticket.png)

*One ticket's page, with its checklist and every step it took.*

![The System page: each machine's lanes, builds and disk, the work running, and the model quota left](docs/images/mac-system.png)

*The System page: the health of each machine, what is running and how much model quota is left.*

![Three iPhone screens: home, a thread with a question, and the inbox](docs/images/phone.png)

*On the iPhone: home, a thread and the inbox.*

## The parts

A job is one agent session doing one step; a build is one compile and test run.

| Part | What it does | Where |
|---|---|---|
| `yardd` | The service. It is the only process that writes the store | `yard/src/service/` |
| Store | One SQLite database: tickets, events, decisions, the board | `yard/store/src/store/` |
| Conductor | Runs one ticket from claim to merge | `yard/src/conductor/` |
| Dispatcher | Starts conductors from the ready list, up to each machine's caps | `yard/src/dispatcher/` |
| Worker | Runs jobs and builds on a machine and connects out to `yardd` | `yard/src/worker/` |
| Harness layer | Starts and talks to Claude Code, Fiber, Grok Build and Antigravity sessions | `yard/harness/` |
| `yard` | The command line every agent and job uses | `yard/src/cli/` |
| Web pages | Device enrolment, an emergency pause and the file viewer | `yard/console/` |
| App | The user's Mac and iPhone app, in Rust on [Rune](https://github.com/anomalyco/rune) | `app/` |

## Read more

- [Install](yard/deploy/INSTALL.md): from a clean Linux machine to a running yard.
- [The spec](yard/docs/spec.md): why yard exists, its constraints, its vocabulary and its parts.
- [Contracts](yard/docs/contracts.md): what each module holds and what must not break between them.
- [Pipeline](yard/docs/design/pipeline.md) and [parks](yard/docs/design/parks.md): how a ticket's steps are configured, and who acts when a ticket is blocked.
- [Roles](yard/docs/design/roles.md): the long-running agents, their charters and their memory.
- [Models](yard/docs/design/models.md) and [harnesses](yard/docs/design/harness.md): how a job's model is picked and how its session runs.
- [Console API](yard/docs/design/console-api.md) and [app](yard/docs/design/app.md): what the user's app reads and writes, and its screens.
- [App QA run brief](app/qa/brief.md) and [flows](app/qa/flows.md): how the daily app QA helper captures finding screenshots and hands them back for filing.
- Repo-wide checks: `sh yard/scripts/repo-checks.sh`, from the repo root, runs in seconds the checks of the files as a whole: migration versions, the stream leak scan, the deploy units, the briefs' phrases, the GitHub fixtures, the hermetic-test lint (`yard/lint`) and that no dev-dependency changes a shared package's features (`cargo tree`). CI's `check` job runs it on every PR, it is yard's `merge_check`, and it belongs at the head of the local check; its header lists the checks.
- [Eval](yard/docs/design/eval.md) and [bench](yard/docs/design/bench.md): how yard is measured.

The full map of the docs is in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE).
