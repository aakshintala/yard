-- t-1231: a role's or the owner's decision post on a ticket mints a
-- `D-<ticket>-<n>` id, numbered with the unpark rulings, so
-- `yard ticket place` can name it (pipeline.md). `post` is the decision
-- post it was minted for: the post carries it to briefs and running jobs,
-- so the row is not carried again.
ALTER TABLE decisions ADD COLUMN post INTEGER REFERENCES posts(id);
