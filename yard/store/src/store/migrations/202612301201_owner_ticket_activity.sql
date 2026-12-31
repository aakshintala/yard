-- Activity reads owner ticket changes without scanning other actors' history.
CREATE INDEX owner_ticket_changes_at ON events(at)
    WHERE name IN ('ticket.owner_change', 'ticket.priority', 'ticket.merge_hold', 'close.requested')
      AND json_extract(payload, '$.by') = 'owner';
