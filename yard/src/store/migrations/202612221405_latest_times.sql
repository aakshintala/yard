-- Search orders its matches by latest activity. These find the latest time
-- of one thread's replies and of one ticket's events by a seek, however long
-- its history is (`store/board_search.rs`). They order nothing across threads
-- or tickets.
--
-- `id > 0` and `seq > 0` hold for every row. They are here so that only a
-- read that says the same can use these: another read of a thread's posts or a
-- ticket's events that names no order keeps getting them in the order written.
CREATE INDEX posts_topic_at ON posts (topic, at)
    WHERE kind NOT IN ('event', 'closed') AND id > 0;
CREATE INDEX events_ticket_at ON events (ticket_id, at) WHERE seq > 0;
