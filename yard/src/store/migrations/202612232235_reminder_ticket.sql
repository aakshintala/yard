-- t-1477: the ticket a timed reminder is about, for the facts its run's brief
-- gives (docs/design/roles.md section 2a). Apart from `ticket`, which names the
-- trigger's ticket: that ticket's close settles the row, and this one's never
-- does. NULL for rows added before this.
ALTER TABLE commitments ADD COLUMN about_ticket INTEGER;
