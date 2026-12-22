-- A guard claiming a job's build proves it gained a slot. A check's hold
-- is not a slot-run claim and does not reset the ticket's wait history.
CREATE TRIGGER slot_wait_claimed AFTER UPDATE OF claim_by_ms ON slot_holds
WHEN NEW.claim_by_ms IS NULL AND instr(NEW.key, '.slot.') > 0
BEGIN
    DELETE FROM slot_waits WHERE ticket = NEW.ticket;
END;

CREATE TRIGGER slot_wait_unparked AFTER INSERT ON events
WHEN NEW.name = 'unparked'
BEGIN
    DELETE FROM slot_waits WHERE ticket = NEW.ticket_id;
END;
