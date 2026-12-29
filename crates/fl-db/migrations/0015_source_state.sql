-- Sync plan, step 2. Each source keeps its own last failure beside its last
-- success. `error` is a `SyncError` as JSON and stays until the source syncs
-- again. `due`: ask GitHub again now, whatever the two times say.
ALTER TABLE sync_state ADD COLUMN failed_at INTEGER;
ALTER TABLE sync_state ADD COLUMN error TEXT;
ALTER TABLE sync_state ADD COLUMN due INTEGER NOT NULL DEFAULT 0;
