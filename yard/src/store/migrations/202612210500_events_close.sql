-- t-1189: the Done page of tickets reads closed tickets newest close first
-- from the events that close them, not by sorting every closed ticket.
CREATE INDEX events_close ON events (at, ticket_id)
    WHERE name IN ('after_merge.done', 'close.requested');
