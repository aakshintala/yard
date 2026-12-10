-- Notifications (docs/design/console-api.md, Amendment 2026-12-05 (9)):
-- the devices the console's push subscriptions name, and the owner's four
-- switches. The key pair that signs the sends is a file, not a row.
-- AUTOINCREMENT: a removed device's id is never given to another, so a queued
-- retry or a late answer cannot reach a device it was not made for.
CREATE TABLE push_subscriptions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    endpoint TEXT NOT NULL UNIQUE,
    p256dh TEXT NOT NULL,
    auth TEXT NOT NULL,
    label TEXT NOT NULL,
    -- The key pair and console origin it was made under (`crate::push::binding`);
    -- a subscription whose binding is no longer the current one is ended.
    bound_to TEXT NOT NULL,
    added_at INTEGER NOT NULL,
    last_sent_at INTEGER,
    -- When this device's sends began failing; NULL while they succeed.
    failing_since INTEGER
);

CREATE TABLE push_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    permission INTEGER NOT NULL,
    needs_you INTEGER NOT NULL,
    alerts INTEGER NOT NULL,
    replies INTEGER NOT NULL
);
INSERT INTO push_settings (id, permission, needs_you, alerts, replies) VALUES (1, 1, 1, 1, 0);
