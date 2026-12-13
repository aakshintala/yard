# yard

Yard is the software factory that builds [Fiber](https://github.com/aakshintala/fiber). Model agents take tickets to merged pull requests. A few long-lived role agents and one person run it from a message board.

It is built for one person's use, not as a product. The general version of these ideas is planned for Fiber 2 ([spec](https://github.com/aakshintala/fiber-v002-spec)). This README is for anyone curious about how it works.

![Design mock of the console on the Mac: a channel of threads between the roles and the owner](docs/images/mac-channel.png)

*Design mock: the console on the Mac, showing one channel of threads between the roles and the owner.*

## The ideas

**Cost per merge is the target.** Yard aims for the fewest agent turns and tokens per merged change, while catching no fewer bugs. It replaced about 31,000 lines of bash lane tooling. When the roles were asked, none could name a defect in two weeks that a tool refusal had stopped and CI plus review would have missed. The case for each rule is in the [spec](yard/docs/spec.md).

**A program runs the ticket, not an agent.** The conductor is a state machine. It moves a ticket from claim to merge and starts a model only for work that needs judgement: diagnose, build, review, fix. It keeps no state file. On every run it works out where a ticket is from the pull request and an append-only event log.

**A stopped ticket says who must act.** When the conductor can't go on, it parks the ticket. The park records what it saw, who has to act, and the commands that end the park. Waiting on CI or a free build slot is a wait, not a park, and needs no one.

**Roles, not chat.** A few persistent agents each own an area, such as design, running the factory, or tools and machines. A role decides within its area. A second role ratifies the bigger decisions, and the owner keeps a short list of things only they decide. Roles start as short sessions when there's something for them, and remember through what they write to the store.

**One board for everyone.** Roles, lanes and the owner talk in threads, not terminals. A thread can carry a question with options, a form or a permission request, answered in place. The owner reads it in a web console and a native app for the Mac and the iPhone.

**Review comes from another model family.** A change is reviewed by a model from a different maker than the one that wrote it. Rounds are bounded: each finding is fixed and checked by a scoped verify, and a stop rule ends the loop. A bug is built only after its cause is confirmed.

**Measured, not guessed.** Process changes are tried against a baseline. Model picks are compared by rerunning frozen past tickets. Each job's model comes from a list ordered by price and remaining quota, and a failure doesn't move the pick up to a pricier model.

**Any harness.** Jobs run on Claude Code, pi, Fiber or Muse behind one harness layer, which starts, resumes, messages and logs each session.

![Design mock of one ticket's page: what it is for, its checklist, and every step it took](docs/images/mac-ticket.png)

*Design mock: one ticket's page, with its checklist and every step it took.*

## How a ticket moves

```mermaid
flowchart LR
  claim[Claim] --> diagnose[Diagnose<br/>bugs only]
  diagnose --> build[Build]
  build --> check[Local check]
  check --> pr[Push, open PR]
  pr --> ci[Wait for CI]
  ci --> review[Review]
  review -->|findings| fix[Fix and verify]
  fix --> review
  review -->|clean| merge[Merge]
  merge --> after[Close, clean up]
```

A step that can't go on parks the ticket for a named role or the owner. Builds and checks take a slot from a per-machine cap, separate from the cap on how many tickets run at once. The full path, with its rules, is [spec section 4.4](yard/docs/spec.md) and [pipeline.md](yard/docs/design/pipeline.md).

![Design mock of the System page: what is running, what is parked, and the health of each machine](docs/images/mac-system.png)

*Design mock: the System page, showing what is running, what is parked and the health of each machine.*

## The parts

| Part | What it does | Where |
|---|---|---|
| `yardd` | The service. It is the only process that writes the store | `yard/src/service/` |
| Store | One SQLite database: tickets, events, decisions, the board | `yard/src/store/` |
| Conductor | Runs one ticket from claim to merge | `yard/src/conductor/` |
| Dispatcher | Starts conductors from the ready list, up to each machine's caps | `yard/src/dispatcher/` |
| Worker | Runs jobs and builds on a machine and connects out to `yardd` | `yard/src/worker/` |
| Harness layer | Starts and talks to Claude Code, pi, Fiber and Muse sessions | `yard/harness/` |
| `yard` | The command line every role and job uses | `yard/src/cli/` |
| Console | The owner's web app | `yard/console/` |
| App | A native Mac and iPhone client of the console, in Rust on [Rune](https://github.com/anomalyco/rune) | `app/` |

![Design mock of the console at phone width: home, a thread and the inbox](docs/images/phone.png)

*Design mock: the console at phone width, showing home, a thread and the inbox.*

These are design mocks, not screenshots of the running system, and all their data is made up. The mocks are in [`yard/docs/design/mocks/`](yard/docs/design/mocks/).

## Read more

- [The spec](yard/docs/spec.md): why yard exists, its constraints, its vocabulary and its parts.
- [Contracts](yard/docs/contracts.md): what each module holds and what must not break between them.
- [Pipeline](yard/docs/design/pipeline.md) and [parks](yard/docs/design/parks.md): how a ticket's steps are configured, and who acts when one stops.
- [Roles](yard/docs/design/roles.md): charters, memory and activations.
- [Models](yard/docs/design/models.md) and [harnesses](yard/docs/design/harness.md): how a job's model is picked and how its session runs.
- [Console](yard/docs/design/console-api.md) and [app](yard/docs/design/app.md): the owner's screens.
- [Eval](yard/docs/design/eval.md) and [bench](yard/docs/design/bench.md): how yard is measured.

The full map of the docs is in [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE).
