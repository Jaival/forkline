-- Sync plan, step 1. Until now the ETag of a list was saved before its rows,
-- so labels and contributors whose sync failed in between stayed missing:
-- GitHub answered 304 from then on. Forget those ETags once, so that both
-- lists are read again.
UPDATE sync_state SET etag = NULL WHERE key GLOB 'repo:*:labels' OR key GLOB 'repo:*:contributors';
