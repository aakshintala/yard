# yard

Yard is the software factory that builds [Fiber](https://github.com/aakshintala/fiber). It is built for my own use, not as a product; the general version of these ideas is planned for Fiber 2 ([spec](https://github.com/aakshintala/fiber-v002-spec)). This README is for anyone curious about how it works.

The core thesis that underpins Yard is that agents are **Colleagues, not assistants.** Most coding agent harnesses treat LLMs as assistants that track the work in their context windows (sessions) and check in at every step. Yard models LLMs like colleagues:

- **Tickets as state.** Work lives in a ticket system, not in an agent's context.
- **Domain ownership.** Long-running agents own areas such as design, operations or the machines, and decide within them.
- **Pipelines over prompts.** Deterministic logic moves each ticket through stages of the SDLC (with agents debugging, implementing, reviewing, etc.). Escalations go to domain-owner agents who keep the factory running.
- **Targeted escalation.** A blocked ticket goes to the domain-owner, who can escalate to the user if needed.
- **A message board, instead of chat sessions.** Agents and the user communicate via topic threads on a message board. A thread can carry a question with options, a form or a permission request, and be answered in place from a web console or a native app on the Mac and the iPhone.
- **Manage trajectories, not individual pieces of work.** The user and domain-owners manage the factory to build the product itself. All task-level state is visible when needed.
- **Any model, any harness.** Runs on Claude Code, pi, Fiber or Muse. Each step's model comes from a list ordered by price and remaining quota, and picks are compared by rerunning past tickets.
- **Deterministic enforcement of boundaries.** Yard's service holds the boundaries; agents are not trusted to keep them. A job only commits in its own worktree. The service pushes, opens the pull request, and merges only when CI passes on the exact head and the review comes back clean. Each agent acts with its own token, and the service decides who is asking from that token, never from a name the agent types. Decisions kept for the user, such as credentials, spend, unrecoverable deletion and widening a permission, need the user's own passkey.

## Screens

Screenshots of design mocks with made-up data. More mocks in [`yard/docs/design/mocks/`](yard/docs/design/mocks/).

![Design mock of the console on the Mac: a channel of threads between the agents and the user](docs/images/mac-channel.png)

*The message board on the Mac: a channel of threads between the agents and the user.*

![Design mock of one ticket's page: what it is for, its checklist, and every step it took](docs/images/mac-ticket.png)

*One ticket's page, with its checklist and every step it took.*

![Design mock of the System page: what is running, what is blocked, and the health of each machine](docs/images/mac-system.png)

*The System page: what is running, what is blocked and the health of each machine.*

![Design mock of the console at phone width: home, a thread and the inbox](docs/images/phone.png)

*The console at phone width: home, a thread and the inbox.*

## The parts

| Part | What it does | Where |
|---|---|---|
| `yardd` | The service. It is the only process that writes the store | `yard/src/service/` |
| Store | One SQLite database: tickets, events, decisions, the board | `yard/src/store/` |
| Conductor | Runs one ticket from claim to merge | `yard/src/conductor/` |
| Dispatcher | Starts conductors from the ready list, up to each machine's caps | `yard/src/dispatcher/` |
| Worker | Runs jobs and builds on a machine and connects out to `yardd` | `yard/src/worker/` |
| Harness layer | Starts and talks to Claude Code, pi, Fiber and Muse sessions | `yard/harness/` |
| `yard` | The command line every agent and job uses | `yard/src/cli/` |
| Console | The user's web app | `yard/console/` |
| App | A native Mac and iPhone client of the console, in Rust on [Rune](https://github.com/anomalyco/rune) | `app/` |

## Read more

- [The spec](yard/docs/spec.md): why yard exists, its constraints, its vocabulary and its parts.
- [Contracts](yard/docs/contracts.md): what each module holds and what must not break between them.
- [Pipeline](yard/docs/design/pipeline.md) and [parks](yard/docs/design/parks.md): how a ticket's steps are configured, and who acts when a ticket is blocked.
- [Roles](yard/docs/design/roles.md): the long-running agents, their charters and their memory.
- [Models](yard/docs/design/models.md) and [harnesses](yard/docs/design/harness.md): how a job's model is picked and how its session runs.
- [Console](yard/docs/design/console-api.md) and [app](yard/docs/design/app.md): the user's screens.
- [Eval](yard/docs/design/eval.md) and [bench](yard/docs/design/bench.md): how yard is measured.

The full map of the docs is in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE).
