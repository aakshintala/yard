-- order.md, Amendment 2026-12-12: a review of a `fixes_main` ticket while
-- main is red marks the findings that say the change does not fix main
-- (`blocks_main`); every other finding is deferred to a follow-up ticket,
-- whose id is kept here. `state` is then `deferred`.
ALTER TABLE findings ADD COLUMN blocks_main INTEGER NOT NULL DEFAULT 0 CHECK (blocks_main IN (0, 1));
ALTER TABLE findings ADD COLUMN follow_up INTEGER REFERENCES tickets (id);
-- A finding of a review whose brief did not ask about red main: the reviewer
-- never assessed `blocks_main`, so it is not deferred for it.
ALTER TABLE findings ADD COLUMN unasked INTEGER NOT NULL DEFAULT 0 CHECK (unasked IN (0, 1));
