-- Registration cleanup searches only placement and host-loss events.
CREATE INDEX events_placed_host ON events (json_extract(payload, '$.host'), ticket_id) WHERE name = 'placed';
CREATE INDEX events_moved_to ON events (json_extract(payload, '$.to'), ticket_id) WHERE name = 'placement.moved';
CREATE INDEX events_moved_from ON events (json_extract(payload, '$.from'), ticket_id) WHERE name = 'placement.moved';
CREATE INDEX events_placement_latest ON events (ticket_id, seq) WHERE name IN ('placed', 'placement.moved');
CREATE INDEX events_host_lost ON events (ticket_id, seq) WHERE name = 'parked' AND json_extract(payload, '$.reason') = 'host_lost';
