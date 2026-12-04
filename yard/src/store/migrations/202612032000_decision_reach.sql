-- Decision reach (docs/design/roles.md, section 2b). A decision post has a
-- reach: `ticket`, which settles only its ticket, or `repo`, a rule every
-- ticket in `repo` must follow until `doc_ticket`, whose PR writes it into
-- `doc`, merges. `replaces` names the decision this one supersedes. All are
-- NULL on posts of other kinds; a decision from before this migration has
-- `reach` NULL and reads as `ticket`.
ALTER TABLE posts ADD COLUMN reach TEXT CHECK (reach IN ('ticket', 'repo'));
ALTER TABLE posts ADD COLUMN repo TEXT;
ALTER TABLE posts ADD COLUMN doc TEXT;
ALTER TABLE posts ADD COLUMN doc_ticket INTEGER REFERENCES tickets (id);
ALTER TABLE posts ADD COLUMN replaces INTEGER REFERENCES posts (id);
CREATE INDEX posts_repo_decisions ON posts (repo) WHERE reach = 'repo';
