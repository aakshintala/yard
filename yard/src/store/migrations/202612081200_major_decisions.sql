-- Minor and major decisions (docs/design/roles.md, section 2b, ticket
-- R19). `major` is 1 on a major decision, which takes effect when the role
-- it is addressed to ratifies it, and 0 on a minor one, which stands from
-- the moment it is recorded; NULL on posts of other kinds and on decisions
-- from before this migration, which read as standing. `verdict` is
-- `ratified` on a reply recorded as a major decision's ratification and
-- `objection` on one recorded as an objection to a decision; NULL on every
-- other post. A decision written since this migration is a topic root, so
-- its verdicts are replies in its topic.
ALTER TABLE posts ADD COLUMN major INTEGER CHECK (major IN (0, 1));
ALTER TABLE posts ADD COLUMN verdict TEXT CHECK (verdict IN ('ratified', 'objection'));
CREATE INDEX posts_verdicts ON posts (topic) WHERE verdict IS NOT NULL;
