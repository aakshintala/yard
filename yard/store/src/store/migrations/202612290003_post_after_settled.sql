-- A post after the latest settled declaration still needs its own run if
-- the activation times out, even when the post was delivered mid-run.
ALTER TABLE activations ADD COLUMN post_after_settled INTEGER NOT NULL DEFAULT 0
    CHECK (post_after_settled IN (0, 1));
