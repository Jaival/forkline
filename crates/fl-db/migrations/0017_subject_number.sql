-- Sync plan, step 4. The number of the issue or pull request a thread is
-- about, so that the thread can wait for its item. `subject_refused`: GitHub
-- did not give the item, do not ask again.
ALTER TABLE notifications ADD COLUMN subject_number INTEGER;
ALTER TABLE notifications ADD COLUMN subject_refused INTEGER NOT NULL DEFAULT 0;
CREATE INDEX notifications_waiting ON notifications(repo_id, subject_number)
  WHERE issue_id IS NULL AND subject_number IS NOT NULL;

UPDATE notifications SET subject_number = (SELECT number FROM issues WHERE id = notifications.issue_id);
-- The number of a thread without an item was not kept: read the inbox again.
UPDATE sync_state SET last_modified = NULL WHERE key = 'notifications';
