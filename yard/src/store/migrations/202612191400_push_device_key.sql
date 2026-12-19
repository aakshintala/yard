-- t-1122: the Yard app's device key (docs/design/app.md, Encrypted
-- notifications; D-311-1). An `apns` row may keep the device's P-256 public
-- key, a raw X9.63 point in base64, to which yardd encrypts a notification's
-- title and card id. NULL for a browser and for an app that sent no key.
ALTER TABLE push_subscriptions ADD COLUMN device_key TEXT;
