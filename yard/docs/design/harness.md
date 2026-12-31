<!-- Index made by yard/scripts/split_docs.py. A branch that conflicts here runs `python3 yard/scripts/split_docs.py carry`. -->

# Design: yard runs harnesses itself, reaches a running session, and keeps session logs

Status: proposal, 2026-12-05.
Changes spec 4.4 ("started through the `delegate` binary"), roles.md sections 3, 7 and 10, and worker.md section 9, as listed in "Where this shows elsewhere".
Items marked UNVERIFIED are claims nobody has checked.

Codex is planned again since 2026-12-30.
`yard/harness/src/codex.rs` reads Codex output streams, but no driver a config can name exists yet.
Pi's lane driver has live job and resume evidence; its role support remains unverified.
What is built stays true.

- [harness/layer.md](harness/layer.md): The problem · Evidence · What this design sets · 1. The harness layer · What is copied and what is not · The drivers · Nothing a host refuses starts · A job's environment · What the layer gives the runner · The owner's messages · Where it runs · One path for every harness · When a session is not resumed · A role's helper jobs · Bounded helper output files (contract; not yet implemented) · Edit mode
- [harness/messages-and-logs.md](harness/messages-and-logs.md): 2. A message reaches a running session · What is sent, and to whom · How it arrives · What is recorded · The path · 3. The session log · What is kept · Secrets are removed before anything is written · Saved job output and repair briefs · How it reaches the store · Who reads it · How long · Why yard keeps a session log · 4. Permission prompts
- [harness/activations.md](harness/activations.md): An activation's launch · A status activation's prompt: the facts pack
- [harness/tools.md](harness/tools.md): What a role needs from its tool · What an activation uses today · Required or optional · What limits a role with no reviewer · The six tools · How config names a tool, and what it refuses · When a tool updates · The tickets · A daily canary · Cost · Where this shows elsewhere · Old amendment numbers
