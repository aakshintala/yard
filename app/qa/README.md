# App QA

A daily exploratory QA run of the app against a throwaway `yardd` (t-1027, D-1027-1). It catches what the drawing tests miss, because those check only the paths someone thought of.

- `brief.md`: what the run does, its budget, and how it files findings.
- `flows.md`: the flows it walks first, citing app.md for what the owner expects.
- The driver it walks the app with: `app/AGENTS.md`, QA driver (`app/src/qa.rs`).

## Who runs it

Yard's repo role owns the run, its findings and its cost line (D-1027-1, 1); until t-1064 deploys, that is the coordinator. The run is a repeating commitment the role holds: each day it fires a `due` post and an activation (`yard/docs/design/roles.md`, section 2, commitments; section 3, activations). The activation runs on a Linux host that builds the app, and its cost goes on the activation, within the role's `max_tokens_per_day` and the subscriptions' quota. There is no new spend.

The role adds the commitment once, after this file merges:

```sh
yard commitment add --role <yard's repo role> --when every:24h --repeat \
  --then "Run the daily app QA: follow app/qa/brief.md in yard's repo, file at most 5 bugs, post the report to the owner."
```

The first run is the commitment's first firing: its report and filed findings are the ticket's last Done item, posted by the role's activation under its own name, not by the build job, which holds no role and files nothing.

`--repeat` needs the role's `max_tokens_per_day`, and a role holds at most 10 repeating commitments (roles.md, section 2). To stop the run: `yard commitment drop <id> --why <reason>`.

## Data

Each run starts its own `yardd` on a fresh store seeded from `yard/examples/app_store.rs`; it never touches the production store. Shots are written under the run's `$TMPDIR` and reach a ticket only as a post's file (`yard post --file`). No PNG goes in the repo.
