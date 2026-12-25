-- Models by wake reason (roles.md section 10, "The model of a session").

-- An owner's post, answer or decision caused this run; `owner_again` is one
-- that arrived while it ran, for the run that follows it.
ALTER TABLE activations ADD COLUMN owner_caused INTEGER NOT NULL DEFAULT 0
    CHECK (owner_caused IN (0, 1));
ALTER TABLE activations ADD COLUMN owner_again INTEGER NOT NULL DEFAULT 0
    CHECK (owner_again IN (0, 1));

-- The `wake_models` key the session's model came from, `normal` once it is
-- on the role's `model`, NULL before its first run fixes it. A session that
-- has run already is on the normal model.
ALTER TABLE sessions ADD COLUMN wake_key TEXT;
UPDATE sessions SET wake_key = 'normal'
 WHERE EXISTS (SELECT 1 FROM activations a
                WHERE a.session_id = sessions.id AND a.model IS NOT NULL);

-- `yard commitment add --normal-model` and `mark`.
ALTER TABLE commitments ADD COLUMN normal_model INTEGER NOT NULL DEFAULT 0
    CHECK (normal_model IN (0, 1));
