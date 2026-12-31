-- The conductor finds a ticket's past evidence by the job, head, commit or
-- review its events name, without stepping over the ticket's other events.
CREATE INDEX events_key_job ON events (ticket_id, json_extract(payload, '$.job'), name) WHERE json_extract(payload, '$.job') IS NOT NULL;
CREATE INDEX events_key_after_job ON events (ticket_id, json_extract(payload, '$.after_job'), name) WHERE json_extract(payload, '$.after_job') IS NOT NULL;
CREATE INDEX events_key_head ON events (ticket_id, json_extract(payload, '$.head'), name) WHERE json_extract(payload, '$.head') IS NOT NULL;
CREATE INDEX events_key_commit ON events (ticket_id, json_extract(payload, '$.commit'), name) WHERE json_extract(payload, '$.commit') IS NOT NULL;
CREATE INDEX events_key_review ON events (ticket_id, json_extract(payload, '$.review'), name) WHERE json_extract(payload, '$.review') IS NOT NULL;
