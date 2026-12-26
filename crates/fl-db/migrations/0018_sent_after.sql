-- A comment, review or reply can reach GitHub although its answer is lost.
-- The highest GitHub id of its kind known before it was first sent; NULL: it
-- was never sent. Before it goes out again, GitHub is asked for a newer one.
ALTER TABLE action_queue ADD COLUMN sent_after INTEGER;
