-- t-1189: open-ticket and park reads must not scan closed ticket history.
CREATE INDEX tickets_open_id ON tickets (id) WHERE state <> 'closed';
CREATE INDEX tickets_by_state ON tickets (state, id);
