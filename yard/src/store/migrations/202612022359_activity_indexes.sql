-- The console's activity reads today's events and posts across every ticket.
CREATE INDEX events_at ON events (at);
CREATE INDEX posts_at ON posts (at);
