-- Month spend, open runs and the no-result streak read only these events.
CREATE INDEX events_check_machine ON events (seq)
WHERE name IN ('check_machine.reserved', 'check_machine.started', 'check_machine.usage');
