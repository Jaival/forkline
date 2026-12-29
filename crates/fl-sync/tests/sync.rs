mod common;

use fl_sync::sync::{FIRST_SYNC_PAGES, MAX_EXTRA_PAGES, SEARCH_MAX_HITS};
use fl_db::sync_state::{SourceKey, State, save_failure, save_state};
use fl_sync::{Config, Engine, Polled};
use fl_types::{Action, AuthPoll, Scope, SourceStatus, SyncError, SyncSource, Task, TaskOf, TaskState};
use serde_json::{Value, json};
use wiremock::matchers::{body_partial_json, body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn repo_json(id: i64, name: &str) -> Value {
    json!({
        "id": id, "node_id": format!("R_{id}"), "name": name, "owner": { "login": "o", "id": 10 },
        "description": "d", "language": "Rust", "default_branch": "main", "license": { "spdx_id": "MIT" },
        "private": false, "fork": false, "stargazers_count": 7, "forks_count": 1,
        "pushed_at": "2024-01-01T00:00:00Z", "updated_at": "2024-01-02T00:00:00Z"
    })
}

/// No deep sync, no notifications, viewer known: only `repos` runs.
async fn only_repos(env: &common::Env) {
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO sync_state (key, last_synced_at, poll_interval) VALUES ('notifications', 4102444800, 60);",
            )
        })
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn repo_metadata_pages_starred_and_etag() {
    let env = common::env().await;
    only_repos(&env).await;
    let page2 = format!("{}/user/repos?page=2", env.server.uri());
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .and(header("If-None-Match", "\"e1\""))
        .respond_with(ResponseTemplate::new(304))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .and(wiremock::matchers::query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([repo_json(1, "r")])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("etag", "\"e1\"")
                .insert_header("link", format!("<{page2}>; rel=\"next\"").as_str())
                .set_body_json(json!([repo_json(3000, "new")])),
        )
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user/starred"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([repo_json(4000, "starred-elsewhere")])))
        .mount(&env.server)
        .await;

    // A colour the user picked survives the re-sync of repo 1.
    env.db.write(|c| c.execute_batch("UPDATE repos SET color = 4 WHERE id = 1")).unwrap();
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repos"), 4);
    assert_eq!(env.q::<i64>("SELECT color FROM repos WHERE id = 1"), 4);
    assert_eq!(env.q::<i64>("SELECT stars FROM repos WHERE id = 1"), 7);
    assert_eq!(env.q::<String>("SELECT license FROM repos WHERE id = 3000"), "MIT");
    assert_eq!(env.q::<i64>("SELECT starred FROM repos WHERE id = 4000"), 1);
    assert_eq!(env.q::<i64>("SELECT sum(starred) FROM repos"), 1);
    assert_eq!(env.q::<String>("SELECT etag FROM sync_state WHERE key = 'own'"), "\"e1\"");
    assert!(env.emits(Scope::REPOS) > 0);
    // Own / member repos come from /user/repos only.
    assert_eq!(env.q::<String>("SELECT group_concat(id) FROM (SELECT id FROM repos WHERE member = 1 ORDER BY id)"), "1,3000");
    // Pushed in 2024: too old to auto-pin, and auto-pin does not run again.
    assert_eq!(env.q::<i64>("SELECT sum(pinned) FROM repos"), 0);
    assert_eq!(env.q::<String>("SELECT value_json FROM settings WHERE key = 'auto_pin'"), "1");
}

#[test]
fn auto_pin_takes_recent_member_repos_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = fl_db::Db::open(&dir.path().join("t.db")).unwrap();
    let now = 100 * 86_400;
    let day = 86_400;
    // 12 recent member repos (ids 1..=12, newer id = newer push), one old,
    // one fork, one starred-only.
    let mut sql = String::new();
    for id in 1..=12 {
        sql.push_str(&format!(
            "INSERT INTO repos (id, node_id, owner, name, updated_at, member, pushed_at) VALUES ({id}, 'R', 'o', 'r{id}', 0, 1, {});",
            now - (20 - id) * day
        ));
    }
    sql.push_str(&format!(
        "INSERT INTO repos (id, node_id, owner, name, updated_at, member, pushed_at) VALUES (20, 'R', 'o', 'old', 0, 1, {});
         INSERT INTO repos (id, node_id, owner, name, updated_at, member, is_fork, pushed_at) VALUES (21, 'R', 'o', 'fork', 0, 1, 1, {now});
         INSERT INTO repos (id, node_id, owner, name, updated_at, starred, pushed_at) VALUES (22, 'R', 'x', 'star', 0, 1, {now});",
        now - 50 * day
    ));
    db.write(|c| c.execute_batch(&sql)).unwrap();
    assert_eq!(db.write(|c| fl_sync::sync::auto_pin(c, now)).unwrap(), 10);
    let pinned: String =
        db.read(|c| c.query_row("SELECT group_concat(id) FROM (SELECT id FROM repos WHERE pinned = 1 ORDER BY id)", [], |r| r.get(0))).unwrap();
    assert_eq!(pinned, "3,4,5,6,7,8,9,10,11,12");
    // The user unpins everything: auto-pin does not come back.
    db.write(|c| c.execute_batch("UPDATE repos SET pinned = 0")).unwrap();
    assert_eq!(db.write(|c| fl_sync::sync::auto_pin(c, now)).unwrap(), 0);
}

#[test]
fn auto_pin_skips_a_user_who_already_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let db = fl_db::Db::open(&dir.path().join("t.db")).unwrap();
    db.write(|c| {
        c.execute_batch(
            "INSERT INTO repos (id, node_id, owner, name, updated_at, member, pushed_at, pinned) VALUES (1, 'R', 'o', 'a', 0, 1, 100, 1);
             INSERT INTO repos (id, node_id, owner, name, updated_at, member, pushed_at) VALUES (2, 'R', 'o', 'b', 0, 1, 100);",
        )
    })
    .unwrap();
    assert_eq!(db.write(|c| fl_sync::sync::auto_pin(c, 100)).unwrap(), 0);
    assert_eq!(db.read(|c| c.query_row("SELECT sum(pinned) FROM repos", [], |r| r.get::<_, i64>(0))).unwrap(), 1);
}

/// Search hits for one query; each item is `(node id, database id, updatedAt)`.
fn search_page(hits: &[(&str, i64, &str)]) -> Value {
    let nodes: Vec<Value> = hits.iter().map(|(n, id, u)| json!({ "id": n, "databaseId": id, "updatedAt": u })).collect();
    json!({ "data": { "search": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": nodes } } })
}

/// An issue node as `nodes(ids:)` returns it, in repo 500 (`up/stream`).
fn hit_node(id: i64, number: i64, updated: &str) -> Value {
    let mut n = issue_node(id, number, updated);
    n["__typename"] = json!("Issue");
    n["repository"] = json!({ "databaseId": 500, "id": "R_500", "name": "stream", "owner": { "login": "up" },
        "description": null, "primaryLanguage": null, "defaultBranchRef": { "name": "main" }, "licenseInfo": null,
        "isPrivate": false, "isFork": false, "stargazerCount": 3, "forkCount": 0,
        "pushedAt": "2024-01-01T00:00:00Z", "updatedAt": "2024-01-01T00:00:00Z" });
    n
}

/// Viewer, repos and notifications fresh; no repo pinned: only searches run.
async fn search_env() -> common::Env {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO sync_state (key, last_synced_at) VALUES ('repos', 4102444800);
                 INSERT INTO sync_state (key, last_synced_at, poll_interval) VALUES ('notifications', 4102444800, 60);",
            )
        })
        .unwrap();
    env
}

#[tokio::test(flavor = "multi_thread")]
async fn searches_store_items_and_replace_hits() {
    let env = search_env().await;
    // Issue 1 is cached and current: it is not fetched again.
    env.db.write(|c| c.execute_batch("UPDATE issues SET updated_at = 1704067200 WHERE id = 1")).unwrap();
    // First run only; the next run falls through to the empty default.
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("assignee:@me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_page(&[
            ("I_700", 700, "2024-02-01T00:00:00Z"),
            ("I1", 1, "2024-01-01T00:00:00Z"),
        ])))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("nodes(ids:$ids)"))
        .and(body_string_contains("\"ids\":[\"I_700\"]"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": [hit_node(700, 7, "2024-02-01T00:00:00Z")] } })))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    // The new repo is added Explore-only; the item is a normal issue row.
    assert_eq!(env.q::<i64>("SELECT explore_only FROM repos WHERE id = 500"), 1);
    assert_eq!(env.q::<String>("SELECT title FROM issues WHERE id = 700"), "Title 7");
    assert_eq!(env.q::<String>("SELECT group_concat(issue_id) FROM (SELECT issue_id FROM search_hits WHERE query = 'assigned' ORDER BY 1)"), "1,700");
    let issues = env
        .db
        .read(|c| {
            fl_db::queries::queue::page(
                c,
                &fl_types::QueueQuery { kind: fl_types::QueueKind::Issues, repo_id: None, flat: true },
                None,
                fl_types::PageReq { offset: 0, limit: 10 },
            )
        })
        .unwrap();
    assert_eq!(issues.items.iter().map(|r| r.issue_id).collect::<Vec<_>>(), [Some(700), Some(1)]);

    // Next run: the item left the search, so it leaves the list.
    env.db.write(|c| c.execute_batch("DELETE FROM sync_state WHERE key = 'search'")).unwrap();
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM search_hits"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM issues WHERE id = 700"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_repo_syncs_only_items_that_involve_the_viewer() {
    let env = deep_env(ResponseTemplate::new(204)).await;
    env.db.write(|c| c.execute_batch("UPDATE repos SET open_issues = 5000 WHERE id = 1")).unwrap();
    // The full issue list must not be read.
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("issues(first"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("repo:o/r involves:@me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_page(&[("I_9", 9, "2024-03-01T00:00:00Z")])))
        .mount(&env.server)
        .await;
    let mut node = issue_node(9, 9, "2024-03-01T00:00:00Z");
    node["__typename"] = json!("Issue");
    node["repository"] = json!({ "databaseId": 1 });
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("nodes(ids:$ids)"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": [node] } })))
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT repo_id FROM issues WHERE id = 9"), 1);
    assert_eq!(env.q::<String>("SELECT cursor FROM sync_state WHERE key = 'repo:1:mine'"), "2024-03-01T00:00:00Z");
}

#[tokio::test(flavor = "multi_thread")]
async fn notifications_poll_and_respect_pending_fields() {
    let env = common::env().await;
    env.db
        .write(|c| c.execute_batch("INSERT INTO sync_state (key, last_synced_at) VALUES ('repos', 4102444800);"))
        .unwrap();
    // Marked read locally; GitHub still says unread.
    env.engine.enqueue(Action::NotificationRead { id: "9000".into() }).await.unwrap();
    let thread = |id: &str, n: i64| {
        json!({
            "id": id, "unread": true, "reason": "review_requested", "updated_at": "2024-03-01T00:00:00Z",
            "subject": { "title": format!("T{n}"), "type": "Issue", "url": format!("https://api.github.com/repos/o/r/issues/{n}") },
            "repository": { "id": 1, "node_id": "R1", "name": "r", "owner": { "login": "o" } }
        })
    };
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-poll-interval", "120")
                .insert_header("last-modified", "Fri, 01 Mar 2024 00:00:00 GMT")
                .set_body_json(json!([thread("9000", 1), thread("9001", 2)])),
        )
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT unread FROM notifications WHERE id = '9000'"), 0);
    assert_eq!(env.q::<i64>("SELECT unread FROM notifications WHERE id = '9001'"), 1);
    assert_eq!(env.q::<i64>("SELECT issue_id FROM notifications WHERE id = '9001'"), 2);
    assert_eq!(env.q::<i64>("SELECT poll_interval FROM sync_state WHERE key = 'notifications'"), 120);
    assert!(env.emits(Scope::INBOX) > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn rate_limit_pauses_sync() {
    let env = common::env().await;
    env.db
        .write(|c| c.execute_batch("INSERT INTO sync_state (key, last_synced_at) VALUES ('repos', 4102444800);"))
        .unwrap();
    let reset = fl_sync::now() + 600;
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("x-ratelimit-remaining", "0")
                .insert_header("x-ratelimit-reset", reset.to_string().as_str())
                .set_body_json(json!({ "message": "API rate limit exceeded" })),
        )
        .expect(1)
        .mount(&env.server)
        .await;
    env.engine.sync_once().await;
    let s = env.engine.status().await.unwrap();
    assert_eq!(s.problem, Some(SyncError::Limit { until: reset }));
    // Paused: the next pass makes no request (expect(1) above).
    env.engine.sync_once().await;
}

fn actor(id: i64, login: &str) -> Value {
    json!({ "login": login, "databaseId": id, "avatarUrl": null, "name": null })
}

fn issue_node(id: i64, number: i64, updated: &str) -> Value {
    json!({
        "id": format!("I_{id}"), "databaseId": id, "number": number, "title": format!("Title {number}"),
        "body": "body", "bodyHTML": "<p>body</p>", "state": "OPEN",
        "createdAt": "2024-01-01T00:00:00Z", "updatedAt": updated, "closedAt": null,
        "author": actor(11, "alice"), "milestone": null,
        "labels": { "nodes": [{ "name": "docs" }] },
        "assignees": { "nodes": [actor(12, "bob")] },
        "comments": { "totalCount": 1, "nodes": [{
            "databaseId": id * 10, "body": "c", "bodyHTML": "<p>c</p>",
            "createdAt": "2024-01-01T00:00:00Z", "updatedAt": "2024-01-01T00:00:00Z", "author": actor(11, "alice")
        }]}
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn deep_sync_writes_issues_prs_and_keeps_pending_fields() {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "UPDATE repos SET pinned = 1 WHERE id = 1;
                 INSERT INTO sync_state (key, last_synced_at) VALUES ('repos', 4102444800);
                 INSERT INTO sync_state (key, last_synced_at, poll_interval) VALUES ('notifications', 4102444800, 60);",
            )
        })
        .unwrap();
    // Local close of issue 1 is pending; sync must keep it closed.
    env.engine.enqueue(Action::SetState { issue_id: 1, state: fl_types::IssueState::Closed }).await.unwrap();

    Mock::given(method("GET"))
        .and(path("/repos/o/r/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 100, "name": "bug", "color": "f00" }, { "id": 101, "name": "docs", "color": "0f0" }
        ])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/o/r/contributors"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("languages(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": {
            "languages": { "edges": [{ "size": 99, "node": { "name": "Rust" } }] },
            "releases": { "nodes": [{ "databaseId": 7, "tagName": "v1", "name": "One", "publishedAt": "2024-01-01T00:00:00Z" }] },
            "defaultBranchRef": { "target": { "history": { "nodes": [{
                "oid": "c1", "messageHeadline": "init", "authoredDate": "2024-01-01T00:00:00Z",
                "author": { "user": { "login": "alice" } }, "statusCheckRollup": { "state": "SUCCESS" }
            }]}}}
        }}})))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("issues(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": { "issues": {
            "pageInfo": { "hasNextPage": false, "endCursor": "x" },
            "nodes": [issue_node(1, 1, "2024-02-01T00:00:00Z"), issue_node(3, 3, "2024-02-02T00:00:00Z")]
        }}}})))
        .mount(&env.server)
        .await;
    let mut pr = issue_node(2, 2, "2024-02-03T00:00:00Z");
    let extra = json!({
        "state": "OPEN", "isDraft": true, "mergeable": "MERGEABLE", "mergeStateStatus": "CLEAN",
        "reviewDecision": "APPROVED", "baseRefName": "main", "headRefName": "feat",
        "baseRefOid": "b1", "headRefOid": "h1", "additions": 5, "deletions": 2, "changedFiles": 1,
        "reviewRequests": { "nodes": [{ "requestedReviewer": { "login": "me" } }, { "requestedReviewer": { "combinedSlug": "o/team" } }] },
        "closingIssuesReferences": { "nodes": [{ "databaseId": 3 }] },
        "reviews": { "nodes": [{ "databaseId": 70, "state": "APPROVED", "bodyHTML": "", "submittedAt": "2024-02-03T00:00:00Z", "author": actor(11, "alice") }] },
        "reviewThreads": { "totalCount": 1, "nodes": [{
            "id": "T_new", "isResolved": true, "isOutdated": false, "path": "src/b.rs", "diffSide": "RIGHT",
            "line": 9, "startLine": null, "originalLine": 9,
            "comments": { "nodes": [{ "databaseId": 80, "body": "nit", "bodyHTML": "<p>nit</p>", "createdAt": "2024-02-03T00:00:00Z",
                "author": actor(11, "alice"), "commit": { "oid": "h1" }, "pullRequestReview": { "databaseId": 70 } }] }
        }]},
        "commits": { "nodes": [{ "commit": { "oid": "h1", "messageHeadline": "feat", "authoredDate": "2024-02-03T00:00:00Z",
            "author": { "user": { "login": "alice" } }, "statusCheckRollup": { "state": "FAILURE" } } }] },
        "head": { "nodes": [{ "commit": { "oid": "h1", "statusCheckRollup": { "state": "FAILURE", "contexts": { "nodes": [
            { "databaseId": 90, "name": "ci", "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": "u",
              "startedAt": "2024-02-03T00:00:00Z", "completedAt": "2024-02-03T00:01:00Z" },
            {}
        ]}}}}]}
    });
    pr.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("pullRequests(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": { "pullRequests": {
            "pageInfo": { "hasNextPage": false, "endCursor": "y" }, "nodes": [pr]
        }}}})))
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;

    // Issues, with the pending local state kept.
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "closed");
    assert_eq!(env.q::<String>("SELECT title FROM issues WHERE id = 1"), "Title 1");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM issues WHERE repo_id = 1"), 3);
    assert_eq!(env.q::<i64>("SELECT label_id FROM issue_labels WHERE issue_id = 3"), 101);
    assert_eq!(env.q::<String>("SELECT u.login FROM issue_assignees a JOIN users u ON u.id = a.user_id WHERE a.issue_id = 3"), "bob");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM comments WHERE issue_id = 3"), 1);
    // PR details and children.
    assert_eq!(env.q::<String>("SELECT head_oid FROM pr_details WHERE issue_id = 2"), "h1");
    assert_eq!(env.q::<String>("SELECT check_state FROM pr_details WHERE issue_id = 2"), "FAILURE");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM pr_review_requests WHERE pr_id = 2"), 2);
    assert_eq!(env.q::<i64>("SELECT issue_id FROM issue_links WHERE pr_id = 2"), 3);
    assert_eq!(env.q::<i64>("SELECT review_id FROM review_comments WHERE id = 80"), 70);
    // The old thread 50 is gone (complete list); the new one is resolved.
    assert_eq!(env.q::<i64>("SELECT count(*) FROM review_threads WHERE pr_id = 2"), 1);
    assert_eq!(env.q::<i64>("SELECT is_resolved FROM review_threads WHERE id = 80"), 1);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM checks"), 1);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM pr_commits WHERE pr_id = 2"), 1);
    // Overview.
    // Compare as JSON: key order depends on serde_json's `preserve_order`,
    // which GPUI's dependencies turn on for the whole workspace.
    let languages: serde_json::Value =
        serde_json::from_str(&env.q::<String>("SELECT languages_json FROM repos WHERE id = 1")).unwrap();
    assert_eq!(languages, serde_json::json!([{"name": "Rust", "bytes": 99}]));
    assert_eq!(env.q::<i64>("SELECT on_default_branch FROM commits WHERE oid = 'c1'"), 1);
    assert_eq!(env.q::<String>("SELECT tag FROM releases"), "v1");
    // Cursors for the next incremental run.
    assert_eq!(env.q::<String>("SELECT cursor FROM sync_state WHERE key = 'repo:1:issues'"), "2024-02-02T00:00:00Z");
    assert_eq!(env.q::<String>("SELECT cursor FROM sync_state WHERE key = 'repo:1:pulls'"), "2024-02-03T00:00:00Z");
    assert!(env.q::<i64>("SELECT last_synced_at FROM sync_state WHERE key = 'repo:1'") > 0);
    assert!(env.emits(Scope::PR) > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn device_flow_signs_in_and_writes_viewer() {
    let env = common::env().await;
    env.engine.set_test_token(None);
    env.db.write(|c| c.execute("DELETE FROM settings", [])).unwrap();
    assert!(!env.engine.auth_state().await.unwrap().signed_in);

    Mock::given(method("POST"))
        .and(path("/login/device/code"))
        .and(body_string_contains("client_id=test-client"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": "dc", "user_code": "ABCD-1234", "verification_uri": "https://github.com/login/device",
            "expires_in": 900, "interval": 5
        })))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "error": "slow_down", "interval": 10 })))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .and(body_string_contains("device_code=dc"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "access_token": "gho_new", "token_type": "bearer" })))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer gho_new"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 42, "login": "octo" })))
        .mount(&env.server)
        .await;

    let code = env.engine.auth_start().await.unwrap();
    assert_eq!(code.user_code, "ABCD-1234");
    assert!(matches!(env.engine.auth_poll().await.unwrap(), Polled::Waiting(AuthPoll::Pending { interval: 10 })));
    let identity = match env.engine.auth_poll().await.unwrap() {
        Polled::Done(identity) => identity,
        other => panic!("{other:?}"),
    };
    assert_eq!(identity.viewer.login, "octo");
    assert!(!env.engine.auth_state().await.unwrap().signed_in, "nothing is stored before sign_in");
    env.engine.sign_in(identity).await.unwrap();
    let state = env.engine.auth_state().await.unwrap();
    assert!(state.signed_in && state.client_id_configured && !state.env_override);
    assert_eq!(state.login.as_deref(), Some("octo"));
    assert_eq!(env.q::<String>("SELECT value_json FROM settings WHERE key = 'viewer'"), r#"{"id":42,"login":"octo"}"#);

    env.engine.sign_out().await.unwrap();
    assert!(!env.engine.auth_state().await.unwrap().signed_in);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pasted_token_signs_in_once_github_accepts_it() {
    let env = common::env().await;
    env.engine.set_test_token(None);
    env.db.write(|c| c.execute("DELETE FROM settings", [])).unwrap();
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer ghp_bad"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer ghp_good"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 42, "login": "octo" })))
        .mount(&env.server)
        .await;

    assert!(matches!(env.engine.check_token("  ").await, Err(fl_sync::Error::Invalid(_))));
    assert!(matches!(env.engine.check_token("ghp_bad").await, Err(fl_sync::Error::Unauthorized)));
    assert!(!env.engine.auth_state().await.unwrap().signed_in);

    // Pasted text often has a trailing newline.
    let identity = env.engine.check_token("ghp_good\n").await.unwrap();
    assert_eq!(identity.viewer.login, "octo");
    assert!(!env.engine.auth_state().await.unwrap().signed_in, "nothing is stored before sign_in");
    env.engine.sign_in(identity).await.unwrap();
    let state = env.engine.auth_state().await.unwrap();
    assert!(state.signed_in);
    assert_eq!(state.login.as_deref(), Some("octo"));
    assert_eq!(env.engine.token().as_deref(), Some("ghp_good"));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_client_id_explains_the_dev_override() {
    let env = common::env().await;
    let mut cfg = fl_sync::Config::test(&env.server.uri());
    cfg.client_id = None;
    let engine = fl_sync::Engine::new(env.db.clone(), cfg);
    assert!(!engine.auth_state().await.unwrap().client_id_configured);
    let err = engine.auth_start().await.unwrap_err().to_string();
    assert!(err.contains("FORKLINE_GITHUB_TOKEN"), "{err}");
}

// ---- paging, timeline, contributors, star history ----------------------------

/// Pinned repo 1, everything else fresh; mocks labels, overview, and an empty PR list.
async fn deep_env(contributors: ResponseTemplate) -> common::Env {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "UPDATE repos SET pinned = 1 WHERE id = 1;
                 INSERT INTO sync_state (key, last_synced_at) VALUES ('repos', 4102444800);
                 INSERT INTO sync_state (key, last_synced_at, poll_interval) VALUES ('notifications', 4102444800, 60);",
            )
        })
        .unwrap();
    Mock::given(method("GET")).and(path("/repos/o/r/labels")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&env.server).await;
    Mock::given(method("GET")).and(path("/repos/o/r/contributors")).respond_with(contributors).mount(&env.server).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("languages(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": {} } })))
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("pullRequests(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": { "pullRequests": {
            "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": []
        }}}})))
        .mount(&env.server)
        .await;
    env
}

async fn mount_issues(env: &common::Env, node: Value) {
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("issues(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": { "issues": {
            "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [node]
        }}}})))
        .mount(&env.server)
        .await;
}

fn comment(id: i64) -> Value {
    json!({ "databaseId": id, "body": format!("c{id}"), "bodyHTML": "<p>c</p>",
        "createdAt": "2024-01-01T00:00:00Z", "updatedAt": "2024-01-01T00:00:00Z", "author": actor(11, "alice") })
}

#[tokio::test(flavor = "multi_thread")]
async fn comments_beyond_one_page_are_fetched_with_node_queries() {
    let env = deep_env(ResponseTemplate::new(204)).await;
    let mut node = issue_node(3, 3, "2024-02-01T00:00:00Z");
    node["comments"] = json!({ "totalCount": 3,
        "pageInfo": { "hasPreviousPage": true, "startCursor": "cur1" }, "nodes": [comment(32)] });
    mount_issues(&env, node).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("node(id:$id)"))
        .and(body_string_contains("\"after\":\"cur1\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "node": { "comments": {
            "pageInfo": { "hasPreviousPage": false, "startCursor": "cur0" }, "nodes": [comment(30), comment(31)]
        }}}})))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM comments WHERE issue_id = 3"), 3);
    assert_eq!(env.q::<String>("SELECT group_concat(id) FROM (SELECT id FROM comments WHERE issue_id = 3 ORDER BY id)"), "30,31,32");
}

/// Every list and connection says there is more: each one stops at its own cap.
#[tokio::test(flavor = "multi_thread")]
async fn endless_lists_stop_at_their_page_caps() {
    let env = deep_env(ResponseTemplate::new(204)).await;
    env.db.write(|c| c.execute_batch("DELETE FROM sync_state WHERE key = 'notifications'")).unwrap();
    let next = format!("<{}/notifications?page=2>; rel=\"next\"", env.server.uri());
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(200).insert_header("link", next.as_str()).set_body_json(json!([])))
        .expect(3)
        .mount(&env.server)
        .await;
    let mut node = issue_node(3, 3, "2024-02-01T00:00:00Z");
    node["comments"] = json!({ "totalCount": 5000, "pageInfo": { "hasPreviousPage": true, "startCursor": "c" }, "nodes": [comment(32)] });
    node["timelineItems"] = json!({ "pageInfo": { "hasNextPage": true, "endCursor": "t" }, "nodes": [] });
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("issues(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": { "issues": {
            "pageInfo": { "hasNextPage": true, "endCursor": "i" }, "nodes": [node]
        }}}})))
        .expect(FIRST_SYNC_PAGES as u64)
        .mount(&env.server)
        .await;
    // The same issue is on every page, so its connections are paged each time.
    let per_connection = (FIRST_SYNC_PAGES * MAX_EXTRA_PAGES) as u64;
    for (query, field, info) in [
        ("comments(last:100,before", "comments", json!({ "hasPreviousPage": true, "startCursor": "c" })),
        ("timelineItems(first:100", "timelineItems", json!({ "hasNextPage": true, "endCursor": "t" })),
    ] {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("node(id:$id)"))
            .and(body_string_contains(query))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "node": { field: { "pageInfo": info, "nodes": [] } } } })))
            .expect(per_connection)
            .mount(&env.server)
            .await;
    }

    env.engine.sync_once().await;
    env.assert_all_synced().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rate_limit_between_pages_pauses_and_keeps_the_cursor() {
    let env = deep_env(ResponseTemplate::new(204)).await;
    let mut node = issue_node(3, 3, "2024-02-01T00:00:00Z");
    node["comments"] = json!({ "totalCount": 300, "pageInfo": { "hasPreviousPage": true, "startCursor": "c" }, "nodes": [comment(32)] });
    mount_issues(&env, node).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("node(id:$id)"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "errors": [{ "type": "RATE_LIMITED", "message": "limit" }] })))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    let problem = env.engine.status().await.unwrap().problem;
    assert!(matches!(problem, Some(SyncError::Limit { .. })), "{problem:?}");
    // Half an issue is not written, and the next run starts at the same place.
    assert_eq!(env.q::<i64>("SELECT count(*) FROM issues WHERE id = 3"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM sync_state WHERE key = 'repo:1:issues'"), 0);
    env.engine.sync_once().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_reads_at_most_its_hit_limit() {
    let env = search_env().await;
    let hits: Vec<Value> = (0..100).map(|i| json!({ "id": format!("I_{i}"), "databaseId": 1, "updatedAt": "1970-01-01T00:00:00Z" })).collect();
    // Issue 1 is cached and current, so no hit is fetched in full.
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("assignee:@me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "search": {
            "pageInfo": { "hasNextPage": true, "endCursor": "s" }, "nodes": hits
        }}})))
        .expect(SEARCH_MAX_HITS as u64 / 100)
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn timeline_events_are_written_and_replaced() {
    let env = deep_env(ResponseTemplate::new(204)).await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO issues (id, node_id, repo_id, number, is_pr, state, title, created_at, updated_at) VALUES (3, 'I_3', 1, 3, 0, 'open', 'x', 0, 0);
                 INSERT INTO timeline_events (issue_id, kind, created_at) VALUES (3, 'closed', 1);",
            )
        })
        .unwrap();
    let mut node = issue_node(3, 3, "2024-02-01T00:00:00Z");
    let at = "2024-01-05T00:00:00Z";
    node["timelineItems"] = json!({ "pageInfo": { "hasNextPage": true, "endCursor": "t1" }, "nodes": [
        { "__typename": "LabeledEvent", "createdAt": at, "actor": actor(11, "alice"), "label": { "name": "bug" } },
        { "__typename": "AssignedEvent", "createdAt": at, "actor": actor(11, "alice"), "assignee": { "login": "bob" } },
    ]});
    mount_issues(&env, node).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("node(id:$id)"))
        .and(body_string_contains("\"after\":\"t1\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "node": { "timelineItems": {
            "pageInfo": { "hasNextPage": false, "endCursor": "t2" }, "nodes": [
                { "__typename": "CrossReferencedEvent", "createdAt": at, "actor": null,
                  "source": { "number": 9, "repository": { "nameWithOwner": "o/other" } } },
                { "__typename": "RenamedTitleEvent", "createdAt": at, "actor": actor(11, "alice"), "previousTitle": "a", "currentTitle": "b" },
                { "__typename": "ClosedEvent", "createdAt": at, "actor": actor(11, "alice") },
            ]
        }}}})))
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM timeline_events WHERE issue_id = 3"), 5);
    assert_eq!(env.q::<String>("SELECT payload_json FROM timeline_events WHERE kind = 'labeled'"), r#"{"label":"bug"}"#);
    assert_eq!(env.q::<String>("SELECT payload_json FROM timeline_events WHERE kind = 'assigned'"), r#"{"assignee":"bob"}"#);
    assert_eq!(env.q::<String>("SELECT payload_json FROM timeline_events WHERE kind = 'referenced'"), r##"{"ref":"o/other#9"}"##);
    assert_eq!(env.q::<String>("SELECT payload_json FROM timeline_events WHERE kind = 'renamed'"), r#"{"from":"a","to":"b"}"#);
    assert_eq!(env.q::<Option<String>>("SELECT payload_json FROM timeline_events WHERE kind = 'closed'"), None);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM timeline_events WHERE created_at = 1"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn contributors_are_replaced_and_empty_repo_204_clears_them() {
    let env = deep_env(ResponseTemplate::new(200).set_body_json(json!([
        { "id": 11, "login": "alice", "avatar_url": "a", "contributions": 40 },
        { "id": 12, "login": "bob", "avatar_url": "b", "contributions": 3 },
        { "type": "Anonymous", "name": "x", "contributions": 1 },
    ])))
    .await;
    mount_issues(&env, issue_node(3, 3, "2024-02-01T00:00:00Z")).await;
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repo_contributors WHERE repo_id = 1"), 2);
    assert_eq!(env.q::<i64>("SELECT contributions FROM repo_contributors WHERE user_id = 11"), 40);

    // Same flow with a 204 (empty repo): rows are replaced by nothing.
    let env = deep_env(ResponseTemplate::new(204)).await;
    env.db
        .write(|c| c.execute_batch("INSERT INTO repo_contributors (repo_id, user_id, contributions) VALUES (1, 11, 5);"))
        .unwrap();
    mount_issues(&env, issue_node(3, 3, "2024-02-01T00:00:00Z")).await;
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repo_contributors"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn star_history_gets_one_snapshot_per_day() {
    let env = common::env().await;
    only_repos(&env).await;
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([repo_json(1, "r")])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET")).and(path("/user/starred")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&env.server).await;
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT stars FROM star_history WHERE repo_id = 1"), 7);
    assert_eq!(env.q::<i64>("SELECT day FROM star_history WHERE repo_id = 1"), fl_sync::now() / 86400);
    // Repo 2 was not part of the response: no snapshot.
    assert_eq!(env.q::<i64>("SELECT count(*) FROM star_history WHERE repo_id = 2"), 0);
}

fn star(at: &str, repo: Value) -> Value {
    json!({ "starred_at": at, "repo": repo })
}

async fn mount_repo_lists(env: &common::Env) {
    for p in ["/user/repos", "/user/starred"] {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&env.server)
            .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn explore_reads_following_and_their_recent_stars() {
    let env = common::env().await;
    only_repos(&env).await;
    mount_repo_lists(&env).await;
    let recent = rfc3339(fl_sync::now() - 86_400);
    Mock::given(method("GET"))
        .and(path("/user/following"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "id": 11, "login": "alice" }, { "id": 12, "login": "bob" }
        ])))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/alice/starred"))
        .and(header("accept", "application/vnd.github.star+json"))
        .respond_with(ResponseTemplate::new(200).insert_header("etag", "\"a1\"").set_body_json(json!([
            star(&recent, repo_json(5000, "cool")),
            star("2000-01-01T00:00:00Z", repo_json(5001, "old")),
        ])))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/bob/starred"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([star(&recent, repo_json(1, "r"))])))
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM following"), 2);
    assert_eq!(env.q::<String>("SELECT login FROM users WHERE id = 12"), "bob");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM explore_stars"), 2);
    // New from Explore: not synced, hidden from Repositories.
    assert_eq!(env.q::<i64>("SELECT explore_only * 10 + sync_enabled FROM repos WHERE id = 5000"), 10);
    // Older than 90 days: not stored at all.
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repos WHERE id = 5001"), 0);
    // A repo already known stays a normal repo.
    assert_eq!(env.q::<i64>("SELECT explore_only * 10 + sync_enabled FROM repos WHERE id = 1"), 1);
    assert_eq!(env.q::<String>("SELECT etag FROM sync_state WHERE key = 'explore:11'"), "\"a1\"");
    assert!(env.emits(Scope::REPOS) > 0);

    // Next repo tick: nobody followed any more. The stars cascade away and
    // the Explore-only repo goes with them.
    env.make_due(&[SourceKey::Repos, SourceKey::Explore]);
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM following"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM explore_stars"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repos WHERE id = 5000"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repos WHERE id = 1"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn explore_sends_the_star_etag_and_a_listed_repo_clears_explore_only() {
    let env = common::env().await;
    only_repos(&env).await;
    env.db
        .write(|c| {
            c.execute_batch(
                r#"INSERT INTO following (user_id) VALUES (11);
                 INSERT INTO sync_state (key, etag) VALUES ('following', '"f1"'), ('explore:11', '"a1"');
                 INSERT INTO repos (id, node_id, owner, name, updated_at, explore_only, sync_enabled)
                   VALUES (6000, 'R6', 'o', 'mine-now', 0, 1, 0);
                 INSERT INTO explore_stars (user_id, repo_id, starred_at) VALUES (11, 6000, 4102444800);"#,
            )
        })
        .unwrap();
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([repo_json(6000, "mine-now")])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user/starred"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user/following"))
        .and(header("If-None-Match", "\"f1\""))
        .respond_with(ResponseTemplate::new(304))
        .with_priority(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/alice/starred"))
        .and(header("If-None-Match", "\"a1\""))
        .respond_with(ResponseTemplate::new(304))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    // 304s keep what is stored.
    assert_eq!(env.q::<i64>("SELECT count(*) FROM explore_stars"), 1);
    assert_eq!(env.q::<i64>("SELECT explore_only FROM repos WHERE id = 6000"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_explore_error_stays_at_its_source() {
    let env = common::env().await;
    only_repos(&env).await;
    mount_repo_lists(&env).await;
    Mock::given(method("GET"))
        .and(path("/user/following"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{ "id": 11, "login": "alice" }])))
        .with_priority(1)
        .mount(&env.server)
        .await;
    // Pass 1: the org blocks OAuth Apps. Then 200.
    let blocked = "Although you appear to have the correct authorization credentials, the `buttercup` organization has enabled OAuth App access restrictions";
    Mock::given(method("GET"))
        .and(path("/users/alice/starred"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({ "message": blocked })))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/alice/starred"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;

    for failed in [true, false] {
        env.make_due(&[SourceKey::Explore]);
        env.engine.sync_once().await;
        let s = env.engine.status().await.unwrap();
        // Explore is optional: it never stops sync, and it is no task.
        assert_eq!((s.error, s.problem), (None, None));
        assert!(env.engine.tasks().await.unwrap().iter().all(|t| !matches!(t.state, TaskState::Refused(_))));
        let explore = s.sources.into_iter().find(|s| s.source == SyncSource::Explore).unwrap();
        assert_eq!(explore.error.is_some(), failed, "{:?}", explore.error);
    }
}

/// RFC 3339 for a unix time (UTC), as GitHub sends it.
fn rfc3339(t: i64) -> String {
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs % 3600 / 60, secs % 60)
}

#[tokio::test(flavor = "multi_thread")]
async fn refresh_fetches_items_even_when_github_updated_at_did_not_move() {
    let env = common::env().await;
    // Cached and as new as GitHub's copy: a search pass would skip it.
    env.db.write(|c| c.execute_batch("UPDATE issues SET updated_at = 1704067200 WHERE id = 1")).unwrap();
    let mut node = issue_node(1, 1, "2024-01-01T00:00:00Z");
    node["id"] = json!("I1");
    node["__typename"] = json!("Issue");
    node["repository"] = json!({ "databaseId": 1 });
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("nodes(ids:$ids)"))
        .and(body_string_contains("\"ids\":[\"I1\"]"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": [node] } })))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.refresh(vec![1]).await.unwrap();
    assert_eq!(env.q::<String>("SELECT title FROM issues WHERE id = 1"), "Title 1");
    assert!(env.emits(Scope::PR) > 0);
}

/// The list answers 304 from the second request on, as GitHub does while it
/// does not change.
async fn mount_list_once(env: &common::Env, list: &str, etag: &str, items: Value) {
    Mock::given(method("GET"))
        .and(path(list))
        .and(header("If-None-Match", etag))
        .respond_with(ResponseTemplate::new(304))
        .with_priority(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path(list))
        .respond_with(ResponseTemplate::new(200).insert_header("etag", etag).set_body_json(items))
        .with_priority(2)
        .mount(&env.server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_and_contributors_survive_a_failed_overview() {
    let env = deep_env(ResponseTemplate::new(204)).await;
    mount_list_once(&env, "/repos/o/r/labels", "\"l1\"", json!([{ "id": 102, "name": "new", "color": "00f" }])).await;
    mount_list_once(&env, "/repos/o/r/contributors", "\"c1\"", json!([{ "id": 11, "login": "alice", "contributions": 40 }])).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("languages(first"))
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(&env.server)
        .await;
    mount_issues(&env, issue_node(3, 3, "2024-02-01T00:00:00Z")).await;

    env.engine.sync_once().await;
    assert!(source(&env, repo_source(1, "o/r")).await.error.is_some(), "the overview failed");
    env.make_due(&[SourceKey::Repo(1)]);
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT count(*) FROM labels WHERE repo_id = 1 AND name = 'new'"), 1);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repo_contributors WHERE repo_id = 1"), 1);
}

/// Issue 3 has the label "new", which the label list does not have yet.
async fn env_with_new_label() -> common::Env {
    let env = deep_env(ResponseTemplate::new(204)).await;
    let mut node = issue_node(3, 3, "2024-02-01T00:00:00Z");
    node["labels"] = json!({ "nodes": [{ "name": "new", "color": "00f" }] });
    mount_issues(&env, node).await;
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    env
}

/// The label list has "new" as label 102 now. The issues do not come.
async fn sync_new_label_list(env: &common::Env) {
    mount_list_once(env, "/repos/o/r/labels", "\"l1\"", json!([{ "id": 102, "name": "new", "color": "0f0" }])).await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("issues(first"))
        .respond_with(ResponseTemplate::new(502))
        .with_priority(1)
        .mount(&env.server)
        .await;
    sync_labels(env).await;
}

async fn sync_labels(env: &common::Env) {
    env.make_due(&[SourceKey::Repo(1)]);
    env.engine.sync_once().await;
}

const LABELS_OF_3: &str = "SELECT group_concat(l.name || ' ' || l.color) FROM issue_labels il JOIN labels l ON l.id = il.label_id WHERE il.issue_id = 3";

#[tokio::test(flavor = "multi_thread")]
async fn a_label_shows_on_its_item_before_the_list_has_it() {
    let env = env_with_new_label().await;
    assert_eq!(env.q::<Option<String>>(LABELS_OF_3).as_deref(), Some("new 00f"));
    sync_new_label_list(&env).await;
    assert_eq!(env.q::<Option<String>>(LABELS_OF_3).as_deref(), Some("new 0f0"));
    assert_eq!(env.q::<String>("SELECT json_group_array(id) FROM labels WHERE repo_id = 1"), "[102]");
}

/// The queue knows the labels by their ids, so the list waits for the change.
#[tokio::test(flavor = "multi_thread")]
async fn a_label_change_outlives_the_next_label_list() {
    let env = env_with_new_label().await;
    let label_ids = vec![env.q::<Option<i64>>("SELECT max(label_id) FROM issue_labels WHERE issue_id = 3").expect("the label")];
    env.engine.enqueue(Action::SetLabels { issue_id: 3, label_ids }).await.unwrap();
    sync_new_label_list(&env).await;
    Mock::given(method("PUT"))
        .and(path("/repos/o/r/issues/3/labels"))
        .and(body_partial_json(json!({ "labels": ["new"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&env.server)
        .await;
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
    sync_labels(&env).await;
    assert_eq!(env.q::<Option<String>>(LABELS_OF_3).as_deref(), Some("new 0f0"));
    assert_eq!(env.q::<String>("SELECT json_group_array(id) FROM labels WHERE repo_id = 1"), "[102]");
}

/// A change that is taken back has the labels it had.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_label_change_gets_the_next_label_list() {
    let env = env_with_new_label().await;
    let action = env.engine.enqueue(Action::SetLabels { issue_id: 3, label_ids: vec![] }).await.unwrap();
    sync_new_label_list(&env).await;
    env.engine.cancel(vec![action]).await.unwrap();
    assert_eq!(env.q::<Option<String>>(LABELS_OF_3).as_deref(), Some("new 00f"));
    sync_labels(&env).await;
    assert_eq!(env.q::<Option<String>>(LABELS_OF_3).as_deref(), Some("new 0f0"));
    assert_eq!(env.q::<String>("SELECT json_group_array(id) FROM labels WHERE repo_id = 1"), "[102]");
}

#[tokio::test(flavor = "multi_thread")]
async fn own_repos_survive_a_failed_star_list() {
    let env = common::env().await;
    only_repos(&env).await;
    mount_list_once(&env, "/user/repos", "\"r1\"", json!([repo_json(3000, "new")])).await;
    Mock::given(method("GET"))
        .and(path("/user/starred"))
        .respond_with(ResponseTemplate::new(502))
        .up_to_n_times(1)
        .with_priority(1)
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("GET")).and(path("/user/starred")).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&env.server).await;

    env.engine.sync_once().await;
    env.make_due(&[SourceKey::Repos]);
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<i64>("SELECT member FROM repos WHERE id = 3000"), 1);
}

/// The limit is not a failure of the source that met it, so that source must
/// still be due when sync goes on, also when its first list went through.
#[tokio::test(flavor = "multi_thread")]
async fn a_limit_between_the_repo_lists_leaves_them_due() {
    let env = common::env().await;
    only_repos(&env).await;
    mount_list_once(&env, "/user/repos", "\"r1\"", json!([repo_json(3000, "new")])).await;
    Mock::given(method("GET"))
        .and(path("/user/starred"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "60").set_body_json(json!({ "message": "rate limit" })))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.sync_once().await;
    assert!(matches!(env.engine.status().await.unwrap().problem, Some(SyncError::Limit { .. })));
    assert_eq!(env.q::<i64>("SELECT member FROM repos WHERE id = 3000"), 1);
    let list = source(&env, SyncSource::RepoList).await;
    assert_eq!((list.last_synced_at, list.error), (None, None));
}

/// Repos 1 and 2 pinned, and only they are due.
async fn two_pinned(env: &common::Env) {
    env.db
        .write(|c| {
            c.execute_batch(
                "UPDATE repos SET pinned = 1;
                 INSERT INTO sync_state (key, last_synced_at) VALUES
                   ('repos', 4102444800), ('notifications', 4102444800), ('search', 4102444800), ('explore', 4102444800);",
            )
        })
        .unwrap();
}

async fn sources(env: &common::Env) -> Vec<SourceStatus> {
    env.engine.status().await.unwrap().sources
}

fn repo_source(id: i64, name: &str) -> SyncSource {
    SyncSource::Repo { id, name: name.into() }
}

async fn source(env: &common::Env, source: SyncSource) -> SourceStatus {
    sources(env).await.into_iter().find(|s| s.source == source).unwrap()
}

/// The lists of repo `name` answer, all empty.
async fn mount_empty_repo(env: &common::Env, name: &str) {
    for list in ["labels", "contributors"] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/o/{name}/{list}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&env.server)
            .await;
    }
}

async fn mount_empty_graphql(env: &common::Env) {
    let empty = json!({ "nodes": [], "pageInfo": { "hasNextPage": false, "endCursor": null } });
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": { "issues": empty, "pullRequests": empty } } })))
        .with_priority(u8::MAX)
        .mount(&env.server)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repos_error_stays_until_that_repo_syncs() {
    let env = common::env().await;
    two_pinned(&env).await;
    mount_empty_repo(&env, "other").await;
    mount_empty_graphql(&env).await;
    // Gone once, then back.
    Mock::given(method("GET"))
        .and(path("/repos/o/r/labels"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })))
        .up_to_n_times(1)
        .expect(1)
        .mount(&env.server)
        .await;
    mount_empty_repo(&env, "r").await;

    env.engine.sync_once().await;
    let other = source(&env, repo_source(2, "o/other")).await;
    assert!(other.error.is_none() && other.last_synced_at.is_some(), "{other:?}");
    // The next pass has nothing to do: the broken repo waits its turn.
    env.engine.sync_once().await;
    let broken = source(&env, repo_source(1, "o/r")).await;
    assert_eq!((broken.error, broken.last_synced_at), (Some(SyncError::NotFound), None));
    let s = env.engine.status().await.unwrap();
    assert_eq!((s.problem, s.repos_synced, s.repos_pinned), (None, 2, 2), "not a first sync that never ends");

    env.make_due(&[SourceKey::Repo(1)]);
    env.engine.sync_once().await;
    let back = source(&env, repo_source(1, "o/r")).await;
    assert!(back.error.is_none() && back.last_synced_at.is_some(), "{back:?}");
    assert_eq!(source(&env, repo_source(2, "o/other")).await, other, "the other repo was not asked again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_broken_inbox_does_not_stop_the_repos() {
    let env = common::env().await;
    two_pinned(&env).await;
    env.make_due(&[SourceKey::Inbox]);
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({ "message": "Resource not accessible by token" })))
        .expect(1)
        .mount(&env.server)
        .await;
    mount_empty_repo(&env, "r").await;
    mount_empty_repo(&env, "other").await;
    mount_empty_graphql(&env).await;

    env.engine.sync_once().await;
    assert_eq!(source(&env, SyncSource::Inbox).await.error, Some(SyncError::NoAccess));
    assert_eq!(source(&env, repo_source(1, "o/r")).await.error, None);
    assert!(source(&env, repo_source(1, "o/r")).await.last_synced_at.is_some());
}

/// Offline is a state of all of sync, not a failure of the source that met
/// it: that source is due again at once when the connection is back.
#[tokio::test(flavor = "multi_thread")]
async fn offline_and_back() {
    let env = common::env().await;
    two_pinned(&env).await;
    env.make_due(&[SourceKey::Inbox]);
    env.db.write(|c| c.execute("UPDATE repos SET pinned = 0", [])).unwrap();
    // A free port nobody listens on.
    let address = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let engine = Engine::new(env.db.clone(), Config::test(&format!("http://{address}")));
    engine.set_test_token(Some("test-token"));

    engine.sync_once().await;
    let s = engine.status().await.unwrap();
    assert_eq!(s.problem, Some(SyncError::Offline));
    assert!(s.sources.iter().all(|s| s.error.is_none()), "{:?}", s.sources);

    let server = MockServer::builder().listener(std::net::TcpListener::bind(address).unwrap()).start().await;
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    engine.sync_once().await;
    assert_eq!(engine.status().await.unwrap().problem, None);
}

/// The PR of the seed as GitHub's `nodes(ids:)` answers it.
fn pr_answer(check: &str) -> Value {
    let mut node = issue_node(2, 2, "2024-01-01T00:00:00Z");
    node["id"] = json!("P2");
    node["__typename"] = json!("PullRequest");
    node["repository"] = json!({ "databaseId": 1 });
    node["headRefOid"] = json!("h0");
    let run = json!({ "databaseId": 70, "name": "ci", "status": "COMPLETED", "conclusion": check });
    node["head"] = json!({ "nodes": [{ "commit": { "oid": "h0", "statusCheckRollup": {
        "state": check, "contexts": { "nodes": [run] }
    }}}]});
    json!({ "data": { "nodes": [node] } })
}

async fn mount_nodes(env: &common::Env, answer: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("nodes(ids:$ids)"))
        .respond_with(answer)
        .mount(&env.server)
        .await;
}

async fn asked(env: &common::Env, text: &str) -> usize {
    let requests = env.server.received_requests().await.unwrap();
    requests.iter().filter(|r| r.url.path() == text || String::from_utf8_lossy(&r.body).contains(text)).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_sees_a_finished_check_and_says_when_it_looked() {
    let env = common::env().await;
    env.db.write(|c| c.execute_batch("UPDATE issues SET updated_at = 1704067200 WHERE id = 2")).unwrap();
    mount_nodes(&env, ResponseTemplate::new(200).set_body_json(pr_answer("SUCCESS"))).await;
    let before = fl_sync::now();
    env.engine.refresh(vec![2]).await.unwrap();
    assert_eq!(env.q::<String>("SELECT check_state FROM pr_details WHERE issue_id = 2"), "SUCCESS");
    assert!(env.q::<Option<i64>>("SELECT fetched_at FROM issues WHERE id = 2").is_some_and(|t| t >= before));
    assert_eq!(env.q::<Option<i64>>("SELECT fetched_at FROM issues WHERE id = 1"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_refreshes_of_an_item_at_once_are_one_request() {
    let env = common::env().await;
    let slow = ResponseTemplate::new(200).set_body_json(pr_answer("SUCCESS")).set_delay(std::time::Duration::from_millis(200));
    mount_nodes(&env, slow).await;
    let (a, b) = tokio::join!(env.engine.refresh(vec![2]), env.engine.refresh(vec![2]));
    a.unwrap();
    b.unwrap();
    assert_eq!(asked(&env, "nodes(ids:$ids)").await, 1);
    // Later is another question.
    env.engine.refresh(vec![2]).await.unwrap();
    assert_eq!(asked(&env, "nodes(ids:$ids)").await, 2);
}

/// A refresh that fails fetched nothing: the one that waited for it asks.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_refresh_does_not_answer_for_another() {
    let env = common::env().await;
    let bad = ResponseTemplate::new(502).set_delay(std::time::Duration::from_millis(200));
    mount_nodes(&env, bad).await;
    let (a, b) = tokio::join!(env.engine.refresh(vec![2]), env.engine.refresh(vec![2]));
    assert!(a.is_err() && b.is_err());
}

/// GitHub reads the item before it takes a change, and its answer comes after,
/// two times in a row.
#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_does_not_bring_back_what_a_sent_change_replaced() {
    let env = common::env().await;
    let answer = |state: &str| {
        let mut data = pr_answer("SUCCESS");
        data["data"]["nodes"][0]["state"] = json!(state);
        ResponseTemplate::new(200).set_body_json(data)
    };
    for state in ["OPEN", "CLOSED"] {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains("nodes(ids:$ids)"))
            .respond_with(answer(state).set_delay(std::time::Duration::from_millis(500)))
            .up_to_n_times(1)
            .mount(&env.server)
            .await;
    }
    mount_nodes(&env, answer("OPEN")).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&env.server)
        .await;

    let engine = env.engine.clone();
    let refresh = tokio::spawn(async move { engine.refresh(vec![2]).await });
    for (before, state) in [(0, fl_types::IssueState::Closed), (1, fl_types::IssueState::Open)] {
        while asked(&env, "nodes(ids:$ids)").await == before {
            assert!(!refresh.is_finished(), "the item was not asked for again");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        env.engine.enqueue(Action::SetState { issue_id: 2, state }).await.unwrap();
        assert_eq!(env.engine.process_actions().await.unwrap(), 1);
    }
    refresh.await.unwrap().unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 2"), "open");
}

/// A page of a proxy, not of GitHub: like no connection, and nothing ends.
#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_not_json_is_no_answer() {
    let env = common::env().await;
    env.db.write(|c| c.execute("UPDATE repos SET member = 1", [])).unwrap();
    let page = ResponseTemplate::new(200).set_body_raw("<html>Sign in to the network</html>", "text/html");
    Mock::given(wiremock::matchers::any()).respond_with(page).mount(&env.server).await;
    let refreshed = env.engine.refresh(vec![2]).await;
    assert!(matches!(refreshed, Err(fl_sync::Error::Network(_))), "{refreshed:?}");
    env.make_due(&[SourceKey::Repos, SourceKey::Inbox]);
    env.engine.sync_once().await;
    assert_eq!(env.engine.status().await.unwrap().problem, Some(SyncError::Offline));
    assert_eq!(env.q::<i64>("SELECT count(*) FROM repos WHERE member = 0"), 0, "no list is not an empty list");

    env.server.reset().await;
    mount_nodes(&env, ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": [] } }))).await;
    env.engine.refresh(vec![2]).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn no_refresh_during_a_limit() {
    let env = common::env().await;
    mount_nodes(&env, ResponseTemplate::new(403).insert_header("retry-after", "60")).await;
    assert!(matches!(env.engine.refresh(vec![2]).await, Err(fl_sync::Error::RateLimited { .. })));
    assert!(matches!(env.engine.refresh(vec![2]).await, Err(fl_sync::Error::RateLimited { .. })));
    assert_eq!(asked(&env, "nodes(ids:$ids)").await, 1);
}

/// `sync_now` asks every source again, however fresh. Only the inbox keeps to
/// the interval GitHub gave.
#[tokio::test(flavor = "multi_thread")]
async fn sync_now_asks_every_source_but_the_inbox() {
    let env = common::env().await;
    env.db.write(|c| c.execute_batch("UPDATE repos SET pinned = 1 WHERE id = 1")).unwrap();
    for list in ["/user/repos", "/user/starred", "/repos/o/r/labels", "/repos/o/r/contributors"] {
        Mock::given(method("GET"))
            .and(path(list))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
            .mount(&env.server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(200).insert_header("x-poll-interval", "60").set_body_json(json!([])))
        .mount(&env.server)
        .await;
    mount_empty_graphql(&env).await;
    let sources = ["/user/repos", "/repos/o/r/labels", "search(query", "/user/following", "/notifications"];
    let counts = async || {
        let mut n = Vec::new();
        for s in sources {
            n.push(asked(&env, s).await);
        }
        n
    };
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    let first = counts().await;
    assert!(first.iter().all(|n| *n > 0), "{first:?}");
    env.engine.sync_once().await;
    assert_eq!(counts().await, first, "nothing is due");

    env.engine.sync_now().await.unwrap();
    env.engine.sync_once().await;
    let second = counts().await;
    assert_eq!(second[4], first[4], "the inbox");
    assert!(second[..4].iter().zip(&first).all(|(b, a)| b > a), "{first:?} {second:?}");
}

// ---- every inbox row opens (sync plan, step 4) -----------------------------

/// Only the inbox is due, and no thread of it is new.
async fn quiet_inbox() -> common::Env {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO sync_state (key, last_synced_at) VALUES
                   ('repos', 4102444800), ('search', 4102444800), ('explore', 4102444800);",
            )
        })
        .unwrap();
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(304))
        .with_priority(u8::MAX)
        .mount(&env.server)
        .await;
    env
}

/// The question for the node ids of items GitHub knows by number.
const LOOKUP: &str = "issueOrPullRequest(number:";

async fn mount_lookup(env: &common::Env, answer: Value) {
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains(LOOKUP))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .mount(&env.server)
        .await;
}

async fn poll_inbox(env: &common::Env) {
    env.make_due(&[SourceKey::Inbox]);
    env.engine.sync_once().await;
}

/// Threads without an item: number `n` of repo 1, `n` days old.
fn unknown_threads(env: &common::Env, numbers: std::ops::Range<i64>) {
    env.db
        .write(|c| {
            numbers.clone().try_for_each(|n| {
                c.execute(
                    "INSERT INTO notifications (id, repo_id, subject_type, title, reason, updated_at, subject_number)
                     VALUES (?1, 1, 'Issue', 't', 'mention', ?2, ?3)",
                    [5000 + n, 1_700_000_000 - n * 86_400, n],
                )
                .map(drop)
            })
        })
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_gets_its_item_when_the_item_syncs_later() {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO notifications (id, repo_id, subject_type, title, reason, updated_at, subject_number) VALUES
                   ('9001', 1, 'PullRequest', 'this one', 'mention', 0, 2),
                   ('9002', 1, 'PullRequest', 'another number', 'mention', 0, 3),
                   ('9003', 2, 'PullRequest', 'another repository', 'mention', 0, 2),
                   ('9004', 1, 'Release', 'no number', 'subscribed', 0, NULL);",
            )
        })
        .unwrap();
    mount_nodes(&env, ResponseTemplate::new(200).set_body_json(pr_answer("SUCCESS"))).await;
    env.engine.refresh(vec![2]).await.unwrap();
    let linked: String = env.q("SELECT group_concat(id || ':' || issue_id) FROM notifications WHERE issue_id = 2");
    assert_eq!(linked, "9001:2");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_of_an_unpinned_repository_gets_its_item() {
    let env = quiet_inbox().await;
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": "9100", "unread": true, "reason": "mention", "updated_at": "2024-03-01T00:00:00Z",
            "subject": { "title": "Far away", "type": "Issue", "url": "https://api.github.com/repos/x/far/issues/5" },
            "repository": { "id": 9, "node_id": "R9", "name": "far", "owner": { "login": "x" } }
        }])))
        .mount(&env.server)
        .await;
    mount_lookup(&env, json!({ "data": { "i0": { "issueOrPullRequest": { "id": "I_500" } } } })).await;
    let mut node = issue_node(500, 5, "2024-03-01T00:00:00Z");
    node["__typename"] = json!("Issue");
    node["repository"] = json!({ "databaseId": 9 });
    mount_nodes(&env, ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": [node] } }))).await;

    poll_inbox(&env).await;
    env.assert_all_synced().await;
    assert_eq!(asked(&env, "repository(owner:\\\"x\\\",name:\\\"far\\\"){issueOrPullRequest(number:5)").await, 1);
    assert_eq!(env.q::<Option<i64>>("SELECT issue_id FROM notifications WHERE id = '9100'"), Some(500));
    assert_eq!(env.q::<i64>("SELECT pinned FROM repos WHERE id = 9"), 0);
    assert_eq!(env.q::<String>("SELECT title FROM issues WHERE id = 500"), "Title 5");
    assert!(env.emits(Scope::ISSUES) > 0 && env.emits(Scope::INBOX) > 1);

    // It is in the cache now: the next poll has nothing to ask.
    poll_inbox(&env).await;
    assert_eq!(asked(&env, LOOKUP).await, 1);
}

/// One item is gone, one belongs to an organisation that keeps the app out,
/// and one is there.
#[tokio::test(flavor = "multi_thread")]
async fn an_item_github_refuses_is_asked_for_once() {
    let env = quiet_inbox().await;
    unknown_threads(&env, 2..5);
    let error = |alias: &str, kind: &str| json!({ "type": kind, "path": [alias, "issueOrPullRequest"], "message": kind });
    mount_lookup(
        &env,
        json!({
            "data": { "i0": { "issueOrPullRequest": { "id": "P2" } }, "i1": { "issueOrPullRequest": null }, "i2": null },
            "errors": [error("i1", "NOT_FOUND"), error("i2", "FORBIDDEN")]
        }),
    )
    .await;
    mount_nodes(&env, ResponseTemplate::new(200).set_body_json(pr_answer("SUCCESS"))).await;

    poll_inbox(&env).await;
    env.assert_all_synced().await;
    assert_eq!(env.q::<Option<i64>>("SELECT issue_id FROM notifications WHERE id = '5002'"), Some(2));
    poll_inbox(&env).await;
    env.assert_all_synced().await;
    assert_eq!(asked(&env, LOOKUP).await, 1);
}

/// Any other error says nothing about the item: the inbox shows it, and the
/// next poll asks again.
#[tokio::test(flavor = "multi_thread")]
async fn an_item_that_failed_is_asked_for_again() {
    let env = quiet_inbox().await;
    unknown_threads(&env, 2..4);
    mount_lookup(
        &env,
        json!({
            "data": { "i0": { "issueOrPullRequest": { "id": "P2" } }, "i1": null },
            "errors": [{ "path": ["i1"], "message": "Something went wrong" }]
        }),
    )
    .await;
    mount_nodes(&env, ResponseTemplate::new(200).set_body_json(pr_answer("SUCCESS"))).await;

    poll_inbox(&env).await;
    assert!(source(&env, SyncSource::Inbox).await.error.is_some());
    assert_eq!(env.q::<Option<i64>>("SELECT issue_id FROM notifications WHERE id = '5002'"), Some(2), "the other one is there");
    poll_inbox(&env).await;
    assert_eq!(asked(&env, LOOKUP).await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_poll_asks_for_the_newest_fifty_items() {
    let env = quiet_inbox().await;
    unknown_threads(&env, 1000..1060);
    // One that is done does not count.
    env.db.write(|c| c.execute_batch("UPDATE notifications SET done = 1 WHERE id = '6059'")).unwrap();
    mount_lookup(&env, json!({ "data": {} })).await;

    poll_inbox(&env).await;
    assert_eq!((asked(&env, "number:1000)").await, asked(&env, "number:1049)").await), (1, 1));
    assert_eq!(asked(&env, "number:1050)").await, 0);
    poll_inbox(&env).await;
    assert_eq!((asked(&env, "number:1050)").await, asked(&env, "number:1058)").await), (1, 1));
    assert_eq!(asked(&env, "number:1059)").await, 0);
    poll_inbox(&env).await;
    assert_eq!(asked(&env, LOOKUP).await, 2);
}

// ---- the inbox does not wait (sync plan, step 5) ---------------------------

/// Wait until `done`, at most 10 s.
async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let wait = async {
        while !done().await {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), wait).await.unwrap_or_else(|_| panic!("timed out: {what}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_inbox_updates_during_a_long_first_sync() {
    let env = common::env().await;
    two_pinned(&env).await;
    // The first repository never gets past its labels.
    Mock::given(method("GET"))
        .and(path("/repos/o/r/labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])).set_delay(std::time::Duration::from_secs(60)))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": "9001", "unread": true, "reason": "mention", "updated_at": "2024-03-01T00:00:00Z",
            "subject": { "title": "New", "type": "Release", "url": null },
            "repository": { "id": 1, "node_id": "R1", "name": "r", "owner": { "login": "o" } }
        }])))
        .mount(&env.server)
        .await;
    let sync = tokio::spawn(env.engine.clone().run_sync());
    until("the repository runs", async || source(&env, repo_source(1, "o/r")).await.running).await;
    assert_eq!(asked(&env, "/notifications").await, 0, "not due yet");

    env.make_due(&[SourceKey::Inbox]);
    env.engine.wake();
    until("the inbox updates", async || env.q::<i64>("SELECT count(*) FROM notifications WHERE id = '9001'") == 1).await;
    assert!(source(&env, repo_source(1, "o/r")).await.running, "the repository still runs");
    sync.abort();
}

/// An answer that says how much of the budget of `api` is left.
fn with_budget(answer: ResponseTemplate, api: &str, remaining: i64, reset: i64) -> ResponseTemplate {
    answer
        .insert_header("x-ratelimit-resource", api)
        .insert_header("x-ratelimit-remaining", remaining.to_string().as_str())
        .insert_header("x-ratelimit-reset", reset.to_string().as_str())
}

/// The inbox and the searches are due, and nothing else is.
async fn inbox_and_searches() -> common::Env {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO sync_state (key, last_synced_at) VALUES
                   ('repos', 4102444800), ('explore', 4102444800), ('notifications', 0), ('search', 0);",
            )
        })
        .unwrap();
    env
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_rest_budget_does_not_stop_graphql() {
    let env = inbox_and_searches().await;
    let reset = fl_sync::now() + 600;
    let empty = ResponseTemplate::new(403).set_body_json(json!({ "message": "API rate limit exceeded" }));
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(with_budget(empty, "core", 0, reset))
        .mount(&env.server)
        .await;
    env.engine.sync_once().await;
    assert_eq!((asked(&env, "/notifications").await, asked(&env, "search(query").await), (1, 3));
    let status = env.engine.status().await.unwrap();
    assert_eq!(status.problem, Some(SyncError::Limit { until: reset }));
    assert!(status.sources.iter().all(|s| s.error.is_none()), "a limit is not the failure of a source");

    env.make_due(&[SourceKey::Searches]);
    env.engine.sync_once().await;
    assert_eq!((asked(&env, "/notifications").await, asked(&env, "search(query").await), (1, 6));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_low_graphql_budget_does_not_stop_the_inbox() {
    let env = inbox_and_searches().await;
    let reset = fl_sync::now() + 600;
    let none = json!({ "data": { "search": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] } } });
    Mock::given(method("POST"))
        .and(body_string_contains("search(query"))
        .respond_with(with_budget(ResponseTemplate::new(200).set_body_json(none), "graphql", 10, reset))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(with_budget(ResponseTemplate::new(200).set_body_json(json!([])), "core", 4000, reset))
        .mount(&env.server)
        .await;
    env.engine.sync_once().await;
    assert_eq!((asked(&env, "/notifications").await, asked(&env, "search(query").await), (1, 3));

    // An item of the inbox is unknown: it has to wait for GraphQL.
    unknown_threads(&env, 7..8);
    env.make_due(&[SourceKey::Inbox, SourceKey::Searches]);
    env.engine.sync_once().await;
    assert_eq!((asked(&env, "/notifications").await, asked(&env, "/graphql").await), (2, 3));
    assert_eq!(source(&env, SyncSource::Inbox).await.error, None);
    assert!(matches!(env.engine.refresh(vec![2]).await, Err(fl_sync::Error::RateLimited { until }) if until == reset));
    assert_eq!(asked(&env, "/graphql").await, 3);
}

/// `retry-after` is about all requests, whatever the API.
#[tokio::test(flavor = "multi_thread")]
async fn retry_after_pauses_every_api() {
    let env = inbox_and_searches().await;
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "60"))
        .mount(&env.server)
        .await;
    env.engine.sync_once().await;
    env.make_due(&[SourceKey::Inbox, SourceKey::Searches]);
    env.engine.sync_once().await;
    assert_eq!((asked(&env, "/notifications").await, asked(&env, "/graphql").await), (1, 3), "one pass each");
}

/// Whose token it is costs a REST request too.
#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_token_waits_for_the_limit_too() {
    let env = inbox_and_searches().await;
    let mut cfg = Config::test(&env.server.uri());
    let tokens = fl_sync::auth::Memory::default();
    fl_sync::auth::Tokens::store(&tokens, "github:10", "me-token").unwrap();
    cfg.tokens = std::sync::Arc::new(tokens);
    let engine = Engine::new(env.db.clone(), cfg);
    let empty = ResponseTemplate::new(403).set_body_json(json!({ "message": "API rate limit exceeded" }));
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(with_budget(empty, "core", 0, fl_sync::now() + 600))
        .mount(&env.server)
        .await;
    engine.sync_once().await;
    engine.sync_once().await;
    assert_eq!(asked(&env, "/user").await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn repositories_sync_new_ones_first_then_the_one_on_screen_then_the_oldest() {
    let env = common::env().await;
    two_pinned(&env).await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO repos (id, node_id, owner, name, updated_at, pinned) VALUES
                   (3, 'R3', 'o', 'shown', 0, 1), (4, 'R4', 'o', 'new', 0, 1);
                 INSERT INTO sync_state (key, last_synced_at) VALUES ('repo:1', 100), ('repo:2', 50), ('repo:3', 200);",
            )
        })
        .unwrap();
    for name in ["r", "other", "shown", "new"] {
        mount_empty_repo(&env, name).await;
    }
    mount_empty_graphql(&env).await;
    env.engine.show_repo(Some(3));
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    let requests = env.server.received_requests().await.unwrap();
    let order: Vec<&str> = requests.iter().filter_map(|r| r.url.path().strip_suffix("/labels")).collect();
    assert_eq!(order, ["/repos/o/new", "/repos/o/shown", "/repos/o/other", "/repos/o/r"]);
}

// ---- quiet when idle (sync plan, step 6) -----------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_pass_reports_nothing() {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO sync_state (key, last_synced_at) VALUES
                   ('repos', 4102444800), ('explore', 4102444800), ('notifications', 4102444800), ('search', 4102444800);",
            )
        })
        .unwrap();
    env.engine.sync_once().await;
    env.engine.sync_once().await;
    assert_eq!(env.take_emitted(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pass_without_news_reports_only_that_it_synced() {
    let env = deep_env(ResponseTemplate::new(204)).await;
    env.make_due(&[SourceKey::Inbox]);
    env.db.write(|c| c.execute_batch("INSERT INTO sync_state (key, last_synced_at) VALUES ('explore', 4102444800)")).unwrap();
    mount_list_once(&env, "/repos/o/r/labels", "\"l1\"", json!([{ "id": 101, "name": "docs", "color": "0f0" }])).await;
    mount_list_once(&env, "/repos/o/r/contributors", "\"c1\"", json!([{ "id": 11, "login": "alice", "contributions": 40 }])).await;
    let commit = json!({ "oid": "c1", "messageHeadline": "One", "authoredDate": "2024-01-01T00:00:00Z", "statusCheckRollup": { "state": "SUCCESS" } });
    Mock::given(method("POST"))
        .and(body_string_contains("languages(first"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "repository": {
            "languages": { "edges": [{ "size": 9, "node": { "name": "Rust" } }] },
            "releases": { "nodes": [{ "databaseId": 5, "tagName": "v1", "name": "One", "publishedAt": "2024-01-01T00:00:00Z" }] },
            "defaultBranchRef": { "target": { "history": { "nodes": [commit] } } }
        }}})))
        .with_priority(1)
        .mount(&env.server)
        .await;
    // `since` counts the newest issue in, so GitHub sends it every time.
    let mut node = issue_node(3, 3, "2024-02-01T00:00:00Z");
    node["timelineItems"] = json!({ "nodes": [{ "__typename": "ClosedEvent", "createdAt": "2024-01-01T00:00:00Z", "actor": actor(11, "alice") }] });
    mount_issues(&env, node.clone()).await;
    node["__typename"] = json!("Issue");
    node["repository"] = json!({ "databaseId": 1 });
    mount_nodes(&env, ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": [node] } }))).await;
    Mock::given(method("POST"))
        .and(body_string_contains("search(query"))
        .respond_with(ResponseTemplate::new(200).set_body_json(search_page(&[("I_3", 3, "2024-02-01T00:00:00Z")])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET")).and(path("/notifications")).respond_with(ResponseTemplate::new(304)).mount(&env.server).await;

    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert!(env.emits(Scope::REPOS) > 0 && env.emits(Scope::ISSUES) > 0);
    env.take_emitted();
    env.make_due(&[SourceKey::Repo(1), SourceKey::Searches, SourceKey::Inbox]);
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(env.take_emitted(), [Scope::SYNC; 3]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refresh_reports_only_news() {
    let env = common::env().await;
    for check in ["PENDING", "SUCCESS"] {
        Mock::given(method("POST"))
            .and(body_string_contains("nodes(ids:$ids)"))
            .respond_with(ResponseTemplate::new(200).set_body_json(pr_answer(check)))
            .up_to_n_times(2)
            .mount(&env.server)
            .await;
    }
    for news in [true, false, true, false] {
        env.engine.refresh(vec![2]).await.unwrap();
        assert_eq!(env.take_emitted().iter().any(|s| s.intersects(Scope::PR)), news);
    }
}

/// A search that ends with an error half way has written the items before it.
#[tokio::test(flavor = "multi_thread")]
async fn items_before_an_error_are_reported() {
    let env = inbox_and_searches().await;
    env.db.write(|c| c.execute_batch("UPDATE sync_state SET last_synced_at = 4102444800 WHERE key = 'notifications'")).unwrap();
    let ids: Vec<String> = (300..311).map(|id| format!("I_{id}")).collect();
    let hits: Vec<(&str, i64, &str)> = ids.iter().zip(300..).map(|(node, id)| (node.as_str(), id, "2024-02-01T00:00:00Z")).collect();
    Mock::given(method("POST")).and(body_string_contains("search(query")).respond_with(ResponseTemplate::new(200).set_body_json(search_page(&hits))).mount(&env.server).await;
    let mut node = issue_node(300, 300, "2024-02-01T00:00:00Z");
    node["repository"] = json!({ "databaseId": 1 });
    Mock::given(method("POST"))
        .and(body_string_contains("nodes(ids:$ids)"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": [node] } })))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    mount_nodes(&env, ResponseTemplate::new(502)).await;
    env.engine.sync_once().await;
    assert!(source(&env, SyncSource::Searches).await.error.is_some());
    assert_eq!(env.q::<i64>("SELECT count(*) FROM issues WHERE id = 300"), 1);
    assert!(env.emits(Scope::ISSUES) > 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_is_reported_when_it_starts_and_when_it_ends() {
    let env = inbox_and_searches().await;
    env.db.write(|c| c.execute_batch("UPDATE sync_state SET last_synced_at = 4102444800 WHERE key = 'search'")).unwrap();
    Mock::given(method("GET"))
        .and(path("/notifications"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "2"))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    env.engine.sync_once().await;
    assert_eq!(env.take_emitted(), [Scope::SYNC]);
    // The inbox is due all the time, and waits.
    env.engine.sync_once().await;
    assert_eq!(env.take_emitted(), []);
    env.db.write(|c| c.execute_batch("UPDATE sync_state SET last_synced_at = 4102444800 WHERE key = 'notifications'")).unwrap();
    until("the limit ends", async || {
        env.engine.sync_once().await;
        env.engine.status().await.unwrap().problem.is_none()
    })
    .await;
    env.engine.sync_once().await;
    assert_eq!(env.take_emitted(), [Scope::SYNC]);
}

/// Nobody writes a row when its time comes, so the pass has to look.
#[tokio::test(flavor = "multi_thread")]
async fn a_snooze_that_ends_is_reported_once() {
    let env = quiet_inbox().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO sync_state (key, last_synced_at) VALUES ('notifications', 4102444800);
                 UPDATE notifications SET snoozed_until = 5;",
            )
        })
        .unwrap();
    env.engine.sync_once().await;
    assert_eq!(env.take_emitted(), [Scope::INBOX]);
    env.engine.sync_once().await;
    assert_eq!(env.take_emitted(), []);
}

/// The sources the user waits for: `(name, state)`.
async fn source_tasks(env: &common::Env) -> Vec<(String, String)> {
    let name = |s: &SyncSource| match s {
        SyncSource::Repo { name, .. } => name.clone(),
        other => format!("{other:?}"),
    };
    let tasks = env.engine.tasks().await.unwrap();
    let task = |t: Task| match (&t.what, &t.state) {
        (TaskOf::Source(s), TaskState::Over { .. }) => (name(s), "over".to_owned()),
        (TaskOf::Source(s), state) => (name(s), format!("{state:?}")),
        (what, _) => panic!("{what:?}"),
    };
    tasks.into_iter().map(task).collect()
}

fn named(tasks: &[(&str, &str)]) -> Vec<(String, String)> {
    tasks.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

/// The routine sync is no task. The first one of a repo, "Sync now" and a
/// failure are.
#[tokio::test(flavor = "multi_thread")]
async fn a_source_is_a_task_while_the_user_waits_for_it() {
    let env = common::env().await;
    env.db.write(|c| c.execute("UPDATE repos SET pinned = 1 WHERE id = 1", [])).unwrap();
    mount_empty_graphql(&env).await;
    mount_empty_repo(&env, "r").await;
    for list in ["/user/repos", "/user/starred", "/notifications"] {
        Mock::given(method("GET")).and(path(list)).respond_with(ResponseTemplate::new(200).set_body_json(json!([]))).mount(&env.server).await;
    }
    assert_eq!(source_tasks(&env).await, named(&[("o/r", "Waits")]));
    env.engine.sync_once().await;
    env.assert_all_synced().await;
    assert_eq!(source_tasks(&env).await, named(&[("o/r", "over")]));

    // Due again, as every five minutes.
    env.make_due(&[SourceKey::Repo(1), SourceKey::Searches]);
    assert_eq!(source_tasks(&env).await, named(&[("o/r", "over")]));

    env.take_emitted();
    env.engine.sync_now().await.unwrap();
    assert_eq!(env.take_emitted(), [Scope::SYNC], "the tray shows it at once");
    let waits = [("Searches", "Waits"), ("RepoList", "Waits"), ("Explore", "Waits"), ("o/r", "Waits")];
    assert_eq!(source_tasks(&env).await, named(&waits));
    env.engine.sync_once().await;
    // As they ended.
    let over = [("RepoList", "over"), ("Searches", "over"), ("o/r", "over"), ("Explore", "over")];
    assert_eq!(source_tasks(&env).await, named(&over));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_source_that_failed_is_a_task_until_it_syncs() {
    let env = common::env().await;
    env.db
        .write(|c| {
            save_state(c, SourceKey::Repo(1), &State::synced(1))?;
            save_failure(c, SourceKey::Repo(1), 2, &SyncError::NoAccess)?;
            // Explore is optional.
            save_failure(c, SourceKey::Explore, 2, &SyncError::NoAccess)?;
            c.execute("UPDATE repos SET pinned = 1 WHERE id = 1", [])
        })
        .unwrap();
    assert_eq!(source_tasks(&env).await, named(&[("o/r", "Refused(NoAccess)")]));
    env.db.write(|c| save_state(c, SourceKey::Repo(1), &State::synced(3))).unwrap();
    assert_eq!(source_tasks(&env).await, []);
}
