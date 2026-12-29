//! People the user follows and their recent stars (REST, ETag).

use std::sync::Arc;

use fl_db::Db;
use fl_db::sync_state::{SourceKey, State, save_state, state};
use fl_types::Scope;
use reqwest::Method;
use rusqlite::{OptionalExtension, params};

use super::{Emit, ids_json, list_cached, repo, user};
use crate::github::Github;
use crate::{Result, parse_ts, read, write};

/// Followed users read per run.
pub const MAX_FOLLOWING: usize = 200;
/// Stars older than this leave `explore_stars`.
pub const EXPLORE_DAYS: i64 = 90;
/// Stars read per followed user: the first page.
const STARS_PER_USER: u32 = 30;

/// The people the user follows (`following`) and the first page of each
/// one's stars (`explore_stars`, last `EXPLORE_DAYS`). A repo first seen here
/// is Explore-only and not synced (`explore_only = 1`, `sync_enabled = 0`);
/// Explore-only repos no star references any more are deleted. Stops early,
/// without an error, when the REST budget runs low; the next run goes on.
pub async fn explore(gh: &Github, token: &str, db: &Arc<Db>, now: i64, emit: Emit<'_>) -> Result<()> {
    let mut changed = list_cached(gh, token, db, SourceKey::Following, "/user/following?per_page=100", now, |tx, users| {
        let mut ids = Vec::with_capacity(users.len());
        for u in users.iter().take(MAX_FOLLOWING) {
            ids.extend(user(tx, u)?);
        }
        // Unfollowing cascades to the user's stars.
        tx.execute("DELETE FROM following WHERE user_id NOT IN (SELECT value FROM json_each(?1))", [ids_json(&ids)])?;
        tx.execute("INSERT OR IGNORE INTO following (user_id) SELECT value FROM json_each(?1)", [ids_json(&ids)])?;
        Ok(())
    })
    .await?;

    let followed: Vec<(i64, String)> = read(db, |c| {
        Ok(c.prepare("SELECT u.id, u.login FROM following f JOIN users u ON u.id = f.user_id ORDER BY u.id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    for (user_id, login) in followed {
        if gh.rate().is_some_and(|(remaining, _)| remaining < crate::github::LOW_REMAINING) {
            break;
        }
        let key = SourceKey::StarsOf(user_id);
        let old = read(db, move |c| Ok(state(c, key)?)).await?;
        let mut headers = vec![("Accept", "application/vnd.github.star+json")];
        headers.extend(old.etag.as_deref().map(|e| ("If-None-Match", e)));
        let path = format!("/users/{login}/starred?per_page={STARS_PER_USER}");
        let resp = gh.rest(token, Method::GET, &path, None, &headers).await?;
        let etag = resp.header("etag").map(str::to_owned);
        let stars = (resp.status != 304).then(|| resp.body.as_array().cloned().unwrap_or_default());
        changed |= stars.is_some();
        write(db, move |c| {
            let tx = c.transaction()?;
            if let Some(stars) = &stars {
                tx.execute("DELETE FROM explore_stars WHERE user_id = ?1", [user_id])?;
                for s in stars {
                    let at = s["starred_at"].as_str().map_or(0, parse_ts);
                    if at < now - EXPLORE_DAYS * 86_400 {
                        continue;
                    }
                    let known = s["repo"]["id"]
                        .as_i64()
                        .map(|id| tx.query_row("SELECT 1 FROM repos WHERE id = ?1", [id], |_| Ok(())).optional())
                        .transpose()?
                        .flatten()
                        .is_some();
                    let Some(repo_id) = repo(&tx, &s["repo"], true)? else { continue };
                    if !known {
                        tx.execute("UPDATE repos SET explore_only = 1, sync_enabled = 0 WHERE id = ?1", [repo_id])?;
                    }
                    tx.execute(
                        "INSERT OR REPLACE INTO explore_stars (user_id, repo_id, starred_at) VALUES (?1, ?2, ?3)",
                        params![user_id, repo_id, at],
                    )?;
                }
            }
            save_state(&tx, key, &State { etag, ..State::synced(now) })?;
            tx.commit()?;
            Ok(())
        })
        .await?;
    }

    write(db, move |c| {
        let tx = c.transaction()?;
        tx.execute("DELETE FROM explore_stars WHERE starred_at < ?1", [now - EXPLORE_DAYS * 86_400])?;
        // Explore-only repos nothing points at any more. Pinning clears the
        // flag; a notification or an issue keeps the row.
        tx.execute(
            "DELETE FROM repos WHERE explore_only = 1 AND pinned = 0
               AND NOT EXISTS (SELECT 1 FROM explore_stars e WHERE e.repo_id = repos.id)
               AND NOT EXISTS (SELECT 1 FROM notifications n WHERE n.repo_id = repos.id)
               AND NOT EXISTS (SELECT 1 FROM issues i WHERE i.repo_id = repos.id)",
            [],
        )?;
        save_state(&tx, SourceKey::Explore, &State::synced(now))?;
        tx.commit()?;
        Ok(())
    })
    .await?;
    if changed {
        emit(Scope::REPOS);
    }
    Ok(())
}
