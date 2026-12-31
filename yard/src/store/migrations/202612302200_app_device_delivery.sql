-- What listing and passkey revocation need of an open-app device.
ALTER TABLE app_notification_devices ADD COLUMN credential INTEGER;
ALTER TABLE app_notification_devices ADD COLUMN added_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE app_notification_devices ADD COLUMN last_sent_at INTEGER;

-- Open-app ids start far above push_subscriptions ids: one device id, sent in
-- DELETE and X-Yard-Visible, then names one device of either table.
DELETE FROM sqlite_sequence WHERE name = 'app_notification_devices';
INSERT INTO sqlite_sequence (name, seq) VALUES ('app_notification_devices', 1099511627776);
