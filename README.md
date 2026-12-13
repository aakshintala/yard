# yard

Yard is the software factory that builds [Fiber](https://github.com/aakshintala/fiber). It is built for one person's use, not as a product; the general version of these ideas is planned for Fiber 2 ([spec](https://github.com/aakshintala/fiber-v002-spec)). This README is for anyone curious about how it works.

**Colleagues, not assistants.** Most agent tools treat an LLM like an assistant that tracks the work in its context window and checks in at every step. Yard runs agents more like colleagues:

- **Tickets as state.** Work lives in a ticket system, not in an agent's memory.
- **Code over prompts.** Deterministic logic moves each ticket through claim, build, local check, pull request, CI, review, fixes and merge, and calls a model only for the steps that need judgement: finding a root cause, changing code, reviewing. Review comes from a model by a different maker than the one that wrote the change.
- **Domain ownership.** Long-running agents own areas such as design, operations or the machines, and decide within them.
- **Targeted escalation.** A blocked ticket goes to the one agent or person who has to act, with what went wrong.
- **One board for everyone.** Agents and the user talk in threads, not terminals. A thread can carry a question with options, a form or a permission request, answered in place, from a web console or a native app on the Mac and the iPhone.
- **Manager, not micromanager.** You keep a few decisions for yourself instead of supervising every turn.
- **Any model, any harness.** Jobs run on Claude Code, pi, Fiber or Muse. Each step's model comes from a list ordered by price and remaining quota, and picks are compared by rerunning past tickets.

## Screens

These are design mocks with made-up data, not screenshots of the running system. The mocks are in [`yard/docs/design/mocks/`](yard/docs/design/mocks/).

![Design mock of the console on the Mac: a channel of threads between the agents and the user](docs/images/mac-channel.png)

*The console on the Mac: a channel of threads between the agents and the user.*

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
