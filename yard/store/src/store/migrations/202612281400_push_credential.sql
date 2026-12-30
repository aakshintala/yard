-- A legacy subscription has no known registering passkey.
ALTER TABLE push_subscriptions ADD COLUMN credential INTEGER REFERENCES owner_credentials (id);
