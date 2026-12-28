# Crate split: current dependency inventory

Companion to [crates.md](crates.md), section 2. Read commit:
`9b4ebfa44f6acd25912a4c4c3f7ebc448f206292`.

The following is a **source-level inventory**, not compiler-resolved metadata
and not a selector. For each non-test Rust file under yard/src, group
`crate::<name>` references by its top-level module. Exclude paths with `test`
in a component, the suffix after the first `#[cfg(test)]`, full-line comments,
self references and `testing`. Include every remaining referenced top-level
module once. This deliberately shows potential dependencies across platforms.
It can miss grouped/aliased imports or macro inputs, and an inline cfg(test)
block can obscure later production items. Manually verified witnesses below
establish the cycles independently of the scan. Before extraction, the move
session must resolve every import and cfg branch in its files; this inventory
is not a claim that text matching proves the absence of an edge.

| Caller | References to other top-level modules |
|---|---|
| accounts | none |
| activations | brief, briefs, cli, config, improve, ports, service, session_age, standup, status_note, store, types |
| base_branch | cli, config, import, ports |
| brief | cli, config, dispatcher, sends, store, types |
| briefs | brief, cli, config, improve |
| cli | accounts, activations, brief, briefs, conductor, config, dispatcher, gauges, improve, memory, ports, service, settings, standup, status_note, store, ticket_body, types, worker |
| conductor | briefs, config, dispatcher, ports, sends, session_age, settings, store, subjects, templates, types, worker |
| config | accounts, briefs, cli, conductor, gauges, improve, ports, push, service, session_age, session_log, store, subjects, templates, types |
| cpu_time | none |
| dispatcher | activations, conductor, config, cpu_time, gauges, memory, ports, service, settings, store, types, worker |
| export | config, ports, store, types |
| gauges | none |
| import | config, export, ports, store, types |
| improve | brief, cli, config, store |
| memory | none |
| ports | accounts, activations, brief, briefs, conductor, config, gauges, session_log, store, types, worker |
| push | config, ports, service, store, types |
| sends | briefs, conductor, config, ports, service, store, types |
| service | accounts, activations, base_branch, cli, conductor, config, dispatcher, gauges, improve, memory, ports, push, sends, settings, standup, status_note, store, sync, ticket_body, types, update_helper, worker |
| session_age | ports, types |
| session_log | none; its link to ports::github::redact is documentation, not an import |
| settings | config, dispatcher, ports, store, subjects, types |
| standup | brief, briefs, cli, store |
| status_note | brief, briefs, cli, config, store |
| store | brief, cli, conductor, config, cpu_time, dispatcher, gauges, memory, ports, service, session_age, session_log, status_note, ticket_body, types, worker |
| subjects | config, types |
| sync | conductor, config, import, ports, store, types |
| templates | none |
| ticket_body | service |
| types | none |
| update_helper | ports |
| worker | accounts, activations, cli, config, gauges, ports, service, types, update_helper |

This table covers the production modules declared in lib.rs, rather than
counting bin roots, test helpers or filesystem entries as library modules.
The ticket's rough 37-name/26-in-cycle measurement is not silently relabelled
as a compiler-verified SCC: including documentation references alone adds
session_log -> ports, for example. The important finding survives removing
that false edge: orchestration, configuration, storage and adapters are not
separable by their current module names.

## Concrete back edges and their disposition

* `store/asked.rs:12` imports conductor::ParkReason; at line 61 it matches
  dispatcher::UNPARKED. `conductor/adopt.rs` imports Store. These are real
  storage/event interpretation cycles. Move values/constants down, keep
  admission and dispatch up.
* `store/builds.rs:13` reaches ports, while `ports/git/mod.rs`'s edit-job
  check returns store::GateResult. `conductor/event.rs` imports store row
  types and port values. Lower the value types together; do not merely put
  a trait beside an unchanged concrete Store return type.
* `config/console.rs:130` has Vec<store::FileKind>; store alert methods take
  config. Move FileKind down, convert config to store options above SQL.
  `config/load.rs` also parses service::backup_push::Destination: lower
  destination parsing rather than injecting service into config.
* `cli.rs:34` imports service::server::{self, Request}; service's handlers
  use CLI helpers throughout. Make Request a protocol value, execution a
  service operation and pure helpers shared values. CLI must become a
  client rather than a mutually callable service library.
* `worker/config.rs:188` matches service::workers::REFUSED; service/daemon.rs
  starts workers. Move constants/protocol down and pass worker-control
  capabilities into the service at the binary composition root.
* `ticket_body.rs:6` imports service::console::{heading, section}; the service
  uses ticket-body validation. Share the section parser below both.
* `brief.rs` imports many store row types, while `store/improve.rs` reaches
  brief rendering. Move the rendering upward and immutable facts downward.

The cuts in crates.md cover the remaining edges by ownership: values into
contracts/config/api, SQL into domain crates, orchestration into engine or
roles, effects into adapters, command execution into service and construction
into yard. Downward edges then remain; upward ones must disappear. Any
exception is a blocker for that extraction, not a reason to trust the rough
module inventory as a safe reduced-test plan.

## Test and hidden-input edges

Unit tests frequently use crate::testing, fake ports and real SQL together;
these are dev-dependencies and must be part of reverse closure. Integration
tests include hermetic helpers by path and read scripts, briefs, source and
fixtures at runtime. Build.rs embeds the migrations and version information.
Executable-running tests depend on the full composition root, not just the
public Rust types they import. Shared SQL tables/views/triggers also carry
edges that Cargo cannot discover. These are explicit selection inputs in
the design, and any unresolved input forces the full fallback.
