-- Immediate review alerts still track reply-only delivery, but never enter sweeps.
ALTER TABLE alert_delivery ADD COLUMN batched INTEGER NOT NULL DEFAULT 1 CHECK (batched IN (0, 1));
