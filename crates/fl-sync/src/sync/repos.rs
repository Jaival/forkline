//! Repo metadata and starred flags (REST, ETag), and the first-sign-in auto-pin.

use std::sync::Arc;

use fl_db::Db;
use fl_types::Scope;
use rusqlite::{Connection, params};

use super::{Emit, ids_json, list_cached, repo};
use crate::github::Github;
use crate::{Result, write};

/// Auto-pin: at most this many repos, pushed within `AUTO_PIN_DAYS`.
pub const AUTO_PIN_MAX: i64 = 10;
pub const AUTO_PIN_DAYS: i64 = 45;

/// Sync metadata of every accessible repo and the starred flags.
pub async fn repos(gh: &Github, token: &str, db: &Arc<Db>, now: i64, emit: Emit<'_>) -> Result<()> {
    let owned = list_cached(
        gh,
        token,
        db,
        "repos",
        "/user/repos?per_page=100&sort=updated&affiliation=owner,collaborator,organization_member",
        now,
    )
    .await?;
    let starred = list_cached(gh, token, db, "starred", "/user/starred?per_page=100", now).await?;
    if owned.is_none() && starred.is_none() {
        return Ok(());
    }
    write(db, move |c| {
        let tx = c.transaction()?;
        let mut seen = Vec::new();
        if let Some(owned) = &owned {
            for r in owned {
                seen.extend(repo(&tx, r, true)?);
            }
            tx.execute(
                "UPDATE repos SET member = (id IN (SELECT value FROM json_each(?1)))
                 WHERE member <> (id IN (SELECT value FROM json_each(?1)))",
                [ids_json(&seen)],
            )?;
        }
        if let Some(starred) = &starred {
            let mut ids = Vec::with_capacity(starred.len());
            for r in starred {
                ids.extend(repo(&tx, r, true)?);
            }
            seen.extend(&ids);
            tx.execute(
                "UPDATE repos SET starred = (id IN (SELECT value FROM json_each(?1)))
                 WHERE starred <> (id IN (SELECT value FROM json_each(?1)))",
                [ids_json(&ids)],
            )?;
        }
        // A repo in the user's own or starred lists is not Explore-only (0008).
        tx.execute(
            "UPDATE repos SET explore_only = 0 WHERE explore_only = 1 AND id IN (SELECT value FROM json_each(?1))",
            [ids_json(&seen)],
        )?;
        // GitHub has no star history API: keep one snapshot per repo and day.
        tx.execute(
            "INSERT INTO star_history (repo_id, day, stars)
             SELECT id, ?1, stars FROM repos WHERE id IN (SELECT value FROM json_each(?2))
             ON CONFLICT(repo_id, day) DO UPDATE SET stars = excluded.stars",
            params![now / 86400, ids_json(&seen)],
        )?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    emit(Scope::REPOS | Scope::SYNC);
    Ok(())
}

/// Once per database: when no repo is pinned, pin up to `AUTO_PIN_MAX` of the
/// viewer's own / member repos (not forks) pushed within `AUTO_PIN_DAYS`,
/// newest push first. Returns how many repos were pinned. Waits until the
/// repo list has member rows; the setting `auto_pin` marks it done.
pub fn auto_pin(conn: &mut Connection, now: i64) -> rusqlite::Result<usize> {
    let tx = conn.transaction()?;
    if fl_db::queries::layout::setting(&tx, "auto_pin")?.is_some()
        || !tx.prepare("SELECT 1 FROM repos WHERE member = 1")?.exists([])?
    {
        return Ok(0);
    }
    let pinned = if tx.prepare("SELECT 1 FROM repos WHERE pinned = 1")?.exists([])? {
        0
    } else {
        tx.execute(
            "UPDATE repos SET pinned = 1, explore_only = 0 WHERE id IN (
               SELECT id FROM repos WHERE member = 1 AND is_fork = 0 AND pushed_at >= ?1
               ORDER BY pushed_at DESC LIMIT ?2)",
            params![now - AUTO_PIN_DAYS * 86_400, AUTO_PIN_MAX],
        )?
    };
    fl_db::queries::layout::set_setting(&tx, "auto_pin", "1")?;
    // Home tells the user once what was pinned (closing it deletes the row).
    if pinned > 0 {
        fl_db::queries::layout::set_setting(&tx, "auto_pin_note", &pinned.to_string())?;
    }
    tx.commit()?;
    Ok(pinned)
}
