-- t-3264: the skills a post brought (docs/design/skills.md, "Skills on posts"),
-- and which of them each run's conversation holds. `blob` is the SKILL.md of
-- `version` of the pack of `repo`.
CREATE TABLE post_skills (
    post INTEGER NOT NULL REFERENCES posts(id),
    name TEXT NOT NULL,
    repo TEXT NOT NULL,
    version TEXT NOT NULL,
    blob TEXT NOT NULL,
    PRIMARY KEY (post, name)
) STRICT;

-- What a run's prompt gave its conversation, what it went on from included.
CREATE TABLE activation_skills (
    activation INTEGER NOT NULL REFERENCES activations(id),
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (activation, name, version)
) STRICT;

-- What a message sent into a running run carries.
CREATE TABLE send_skills (
    send INTEGER NOT NULL REFERENCES sends(id),
    name TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (send, name, version)
) STRICT;
