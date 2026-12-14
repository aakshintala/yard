-- The Yard app as a device (docs/design/app.md, Notifications; ticket App 10).
-- `kind` is `web` for a browser's Web Push subscription and `apns` for the
-- app through Apple's push service. An `apns` row keeps the device's token in
-- `endpoint`, empty keys, and the `environment` it registered under:
-- `sandbox` or `production`, which picks Apple's push host.
ALTER TABLE push_subscriptions ADD COLUMN kind TEXT NOT NULL DEFAULT 'web'
    CHECK (kind IN ('web', 'apns'));
ALTER TABLE push_subscriptions ADD COLUMN environment TEXT
    CHECK (environment IS NULL OR environment IN ('sandbox', 'production'));
