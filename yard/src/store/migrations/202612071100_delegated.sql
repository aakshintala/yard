-- What an activation's delegated jobs used (`docs/design/roles.md`, section
-- 3, "An activation delegates"; ticket R11), filled at its end from the
-- `delegate` job records tagged `activation:<id>`, its own job left out.
-- `delegated_jobs` counts them; `delegated_unknown` counts those whose
-- record gives no usage; `delegated_tokens` is their input plus output
-- tokens, NULL when any gave no usage, so a missing figure never reads as
-- an exact one (D-196-4, 3); `delegated_counted` is what the day cap adds
-- (`max_tokens_per_day`): the tokens of the jobs that gave usage. All NULL
-- while it runs, on a runner that cannot list tagged jobs, and on rows from
-- before these columns. No backfill.
ALTER TABLE activations ADD COLUMN delegated_jobs INTEGER;
ALTER TABLE activations ADD COLUMN delegated_tokens INTEGER;
ALTER TABLE activations ADD COLUMN delegated_unknown INTEGER;
ALTER TABLE activations ADD COLUMN delegated_counted INTEGER;
