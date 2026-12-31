-- Keep a settled-timeout post's owner exemption apart from ordinary wakes.
ALTER TABLE activations ADD COLUMN post_after_settled_owner INTEGER NOT NULL DEFAULT 0
    CHECK (post_after_settled_owner IN (0, 1));
