-- A pass handles one role-post member for its recipient, without ending the run.
ALTER TABLE role_batch_members ADD COLUMN pass_why TEXT;
