-- Done replaced Archive (docs/design/console-api.md, Amendment 2026-12-06
-- (10)): the owner's reopen event reads "The owner reopened this thread".
-- Events written before it say "unarchived", and the page draws an event's
-- text as stored, so they are rewritten, headline and body.
UPDATE posts
   SET body = 'The owner reopened this thread',
       headline = 'The owner reopened this thread'
 WHERE kind = 'event' AND body = 'The owner unarchived this thread';
