-- Review trust from the worker's receipt (identities.md, the amendment of
-- 2026-12-06, ticket 21).
--
-- The mark yardd wrote around its send to the review worker is gone: a mark
-- written by the sender cannot prove the send. In its place each launch to
-- the review worker carries a nonce yardd makes for it, kept on the job row
-- with the head the order names. The nonce is a question, not a grant: it
-- says where the job was sent and what its answer must carry, and nothing
-- reads it to grant a token or count a review.
ALTER TABLE jobs DROP COLUMN review_sent;
ALTER TABLE jobs ADD COLUMN review_nonce TEXT;
ALTER TABLE jobs ADD COLUMN review_head TEXT;

-- One row per job the review worker answered for: written only by the
-- handler of its `started`, `find` or `result` answer on a `worker:review`
-- connection, when the answer's nonce and head are the job row's. What a
-- `gh-token` for `worker:review` and the counting of `review.done` and
-- `verify.done` are checked against.
CREATE TABLE review_receipts (
    job_id     INTEGER PRIMARY KEY REFERENCES jobs(id),
    key        TEXT    NOT NULL,
    ticket_id  INTEGER NOT NULL REFERENCES tickets(id),
    repo       TEXT    NOT NULL,
    head       TEXT    NOT NULL,
    connection TEXT    NOT NULL,
    answer     TEXT    NOT NULL CHECK (answer IN ('started', 'find', 'result')),
    at         INTEGER NOT NULL
) STRICT;

CREATE TRIGGER review_receipts_no_update BEFORE UPDATE ON review_receipts
BEGIN
    SELECT RAISE(ABORT, 'a receipt is never changed');
END;

-- The counter `yard review trust-on` raises in the transaction that writes
-- the switch: every act that posts `yard/review` or merges reads it again
-- under the review gate, and a pass that read an older value does neither.
-- A store whose trust is on already starts at 1.
CREATE TABLE review_trust_epoch (
    id    INTEGER PRIMARY KEY CHECK (id = 1),
    epoch INTEGER NOT NULL,
    -- The newest event in the record when the counter last rose: an event
    -- up to it is from before `trust-on`.
    event_seq INTEGER NOT NULL DEFAULT 0
) STRICT;
INSERT INTO review_trust_epoch (id, epoch)
    SELECT 1, (SELECT COUNT(*) FROM review_trust);

-- Each `yard/review` yardd posts, with the counter's value it was posted
-- under, written before the call goes out: a merge is refused while the
-- newest post on its head carries a lower value than the counter.
CREATE TABLE review_posts (
    seq       INTEGER PRIMARY KEY,
    ticket_id INTEGER NOT NULL REFERENCES tickets(id),
    repo      TEXT    NOT NULL,
    head      TEXT    NOT NULL,
    epoch     INTEGER NOT NULL,
    at        INTEGER NOT NULL
) STRICT;
CREATE INDEX review_posts_head ON review_posts (ticket_id, head);
