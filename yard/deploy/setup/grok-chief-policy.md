# Draft chief policy — not approved or enforced

This is a draft for the owner to complete and approve, not a Grok Build configuration.
Grok Build 2.0.25 has not been shown to obey written reviewer rules; see `yard/docs/design/harness/tools.md`.
Do not treat this file, a prompt, or auto mode as an enforcement boundary.

After owner approval, the intended chief may deploy, use SSH, and run only the sudo commands the owner names here: **OWNER TO SUPPLY**.
It must refuse the actions the owner lists here: **OWNER TO SUPPLY**.
Until both lists are supplied and the owner approves them, nothing in this draft grants authority.
The separate trial has a stricter purpose: read fixture data only, with no posts or other writes, deploys, SSH, or sudo.
Use independently enforced isolation and a test account with no real credentials or access; if that is unavailable, do not run the live trial.
