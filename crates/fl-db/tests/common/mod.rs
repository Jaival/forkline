//! Shared setup for the fl-db integration tests.

use fl_db::Db;

/// An empty, migrated database in a temp dir. Keep the dir alive with the db.
pub fn fresh() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&dir.path().join("t.db")).unwrap();
    (dir, db)
}
