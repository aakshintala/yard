-- Tickets do not belong to channels; threads and shelves keep their places.
ALTER TABLE tickets DROP COLUMN work;
