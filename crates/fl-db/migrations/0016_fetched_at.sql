-- Sync plan, step 3. When Forkline last fetched the item from GitHub. NULL:
-- before this column, so long ago.
ALTER TABLE issues ADD COLUMN fetched_at INTEGER;
