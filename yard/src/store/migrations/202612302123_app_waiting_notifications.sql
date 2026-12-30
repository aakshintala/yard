-- App registrations are independent of Apple and the push key.
CREATE TABLE app_notification_devices (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL DEFAULT 'app' CHECK (kind = 'app'),
    token TEXT NOT NULL UNIQUE CHECK (length(token) = 64 AND token NOT GLOB '*[^0-9a-f]*'),
    label TEXT NOT NULL
) STRICT;

CREATE TABLE app_waiting_notifications (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    device_id INTEGER NOT NULL REFERENCES app_notification_devices(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    subtitle TEXT,
    body TEXT NOT NULL,
    thread INTEGER,
    record TEXT,
    created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX app_waiting_notifications_page ON app_waiting_notifications(device_id, id);
CREATE INDEX app_waiting_notifications_expiry ON app_waiting_notifications(created_at);
