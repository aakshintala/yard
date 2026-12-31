-- t-2622: the owner's model and effort pick of one of the owner's threads
-- (docs/design/roles.md section 10, "Owner threads"). No row is `auto` for
-- both. `root` is the thread's root post.
CREATE TABLE thread_picks (
    root INTEGER PRIMARY KEY REFERENCES posts(id),
    model TEXT NOT NULL DEFAULT 'auto' CHECK (model IN ('auto', 'haiku', 'sonnet', 'opus')),
    effort TEXT NOT NULL DEFAULT 'auto' CHECK (effort IN ('auto', 'low', 'medium', 'high'))
) STRICT;
