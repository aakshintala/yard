-- The post's revision the send's text was made from. Null on an earlier send
-- and on one that carries no post's words.
ALTER TABLE sends ADD COLUMN revision INTEGER;

-- The activation whose own user message gave the owner's post, and whether
-- its run ended without the session taking it: such a post is given again.
ALTER TABLE session_posts ADD COLUMN given_in INTEGER REFERENCES activations(id);
ALTER TABLE session_posts ADD COLUMN unread INTEGER NOT NULL DEFAULT 0;
