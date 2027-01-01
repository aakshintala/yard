<!-- Index made by yard/scripts/split_docs.py. A branch that conflicts here runs `python3 yard/scripts/split_docs.py carry`. -->

# Design: identities and tokens

Status: draft 3, 2026-12-02.
Makes spec 4.6 ("the owner signs in with a passkey; each role and each lane gets its own token; lanes run as their own Unix user") buildable.
Items marked UNVERIFIED are claims nobody has checked.

Planned again since 2026-12-30: one GitHub App per install, for anyone to use on Ubuntu first.
Its design is in section 5, "One App in place of two": the tokens it needs and setup turning review trust on are built, and running with one App is not.
A Mac as yard's only home, browser approval and QR sign-in are planned too (sections 3 and 4).
Browser approval is for the planned Linux app; the unbuilt parts of the Mac-only home and of QR sign-in come later and are not being built yet.
Role accounts are still being built.

- [identities/identities.md](identities/identities.md): 0. The one rule · 1. Identities · Keep-list names · Outside GitHub drafts (t-3036, t-3037) · Questions about a rented machine (t-3190) · Commands by identity · Reads by identity: helpers, the owner token and session logs · Stopping a job · Closing a ticket saves its work · A false refusal is overridden by a ratified decision
- [identities/tokens.md](identities/tokens.md): 2. Tokens · Format and storage · Issue, scope, expiry, revocation · How the CLI sends it · The network API · A worker's token on its link · A role session's token · A lane's token: launch to close · `--by`, `--holder` and `--from` stop being trusted text
- [identities/unix-users.md](identities/unix-users.md): 3. Unix users and what protects what · Roles on another worker machine — decided, not built · yardd's host (Linux) · yardd's host (a Mac)
- [identities/lane-hosts.md](identities/lane-hosts.md): A Unix user per role · Remote role command relay · Managed settings and the role rules (2026-12-24) · Lanes share one user · The Mac, a lane host like the others
- [identities/passkey-and-answers.md](identities/passkey-and-answers.md): 4. The owner's passkey · Signing in through the browser, and by QR code · 4a. An answer given in a role's session · A record has a life, and reaches the role that acts
- [identities/app-keys-and-threats.md](identities/app-keys-and-threats.md): 5. The two GitHub App keys and optional outside key · One App in place of two (built in part) · Review trust comes from the worker's receipt · 6. Migration · 7. Threats considered · Owner's steps · Old amendment numbers
