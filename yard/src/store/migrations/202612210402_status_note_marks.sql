-- t-1181 review: a note records the newest event, post and ticket it saw
-- when it was queued, so the activity a settled note consumed is told from
-- the activity after it by id, not by a millisecond that both can share.
ALTER TABLE status_notes ADD COLUMN through_event  INTEGER NOT NULL DEFAULT 0;
ALTER TABLE status_notes ADD COLUMN through_post   INTEGER NOT NULL DEFAULT 0;
ALTER TABLE status_notes ADD COLUMN through_ticket INTEGER NOT NULL DEFAULT 0;
