-- t-1900: the owner's messages each run was given in its prompt, for the cost
-- report by owner thread. `session_posts` follows the conversation: a fresh
-- start deletes its rows and a later prompt moves them. A record already gone
-- cannot be filled in.
CREATE TABLE run_posts (
    activation INTEGER NOT NULL REFERENCES activations (id),
    post INTEGER NOT NULL REFERENCES posts (id),
    PRIMARY KEY (activation, post)
) STRICT;
INSERT INTO run_posts (activation, post)
    SELECT DISTINCT given_in, post FROM session_posts
    WHERE given_in IS NOT NULL AND unread = 0;
