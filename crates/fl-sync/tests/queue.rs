mod common;

use std::time::{Duration, Instant};

use fl_sync::Error;
use fl_types::{Action, DiffSide, DraftReviewComment, IssueState, ReviewEvent, Scope, SyncError, Task, TaskOf, TaskState};
use serde_json::json;
use wiremock::matchers::{body_partial_json, body_string_contains, method, path};
use wiremock::{Mock, ResponseTemplate};

fn close(issue_id: i64) -> Action {
    Action::SetState { issue_id, state: IssueState::Closed }
}

#[tokio::test(flavor = "multi_thread")]
async fn comment_is_local_at_once_and_gets_github_id() {
    let env = common::env().await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/1/comments"))
        .and(body_partial_json(json!({ "body": "hi" })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 555, "body_html": "<p>hi</p>" })))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.enqueue(Action::Comment { issue_id: 1, body_md: "hi".into() }).await.unwrap();
    assert_eq!(env.q::<i64>("SELECT id FROM comments"), -1);
    assert_eq!(env.q::<i64>("SELECT author_id FROM comments"), 10);
    assert_eq!(env.q::<String>("SELECT field FROM pending_fields"), "row");
    assert!(env.emits(Scope::ISSUES) > 0);

    assert_eq!(env.engine.process_actions().await.unwrap(), 1);
    assert_eq!(env.q::<i64>("SELECT id FROM comments"), 555);
    assert_eq!(env.q::<String>("SELECT body_html FROM comments"), "<p>hi</p>");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM pending_fields"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn validation_error_rolls_back_and_keeps_failed_row() {
    let env = common::env().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/1"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({ "message": "Validation Failed", "errors": ["no", { "message": "not now" }] })))
        .expect(2)
        .mount(&env.server)
        .await;

    env.engine.enqueue(close(1)).await.unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "closed");
    env.engine.process_actions().await.unwrap();

    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "open");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM pending_fields"), 0);
    let failed = env.engine.failed_actions().await.unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].summary, "Close o/r#1");
    assert_eq!(failed[0].error, "GitHub 422: Validation Failed: no; not now");
    assert_eq!(env.engine.status().await.unwrap().failed_actions, 1);

    // Retry re-applies the change; discard removes the row.
    env.engine.retry(failed[0].id).await.unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "closed");
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "open");
    env.engine.discard(failed[0].id).await.unwrap();
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn server_error_retries_with_backoff_and_keeps_optimistic_value() {
    let env = common::env().await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/1"))
        .respond_with(ResponseTemplate::new(502))
        .expect(1)
        .mount(&env.server)
        .await;

    env.engine.enqueue(close(1)).await.unwrap();
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "closed");
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
    assert_eq!(env.q::<i64>("SELECT attempts FROM action_queue"), 1);
    assert!(env.q::<i64>("SELECT next_attempt_at - created_at FROM action_queue") >= 2);
    // Not due yet: a second pass sends nothing.
    assert_eq!(env.engine.process_actions().await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn network_error_keeps_action_pending() {
    let env = common::env().await;
    let engine = fl_sync::Engine::new(env.db.clone(), fl_sync::Config::test("http://127.0.0.1:9"));
    engine.set_test_token(Some("t"));
    engine.enqueue(close(1)).await.unwrap();
    engine.process_actions().await.unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "closed");
    assert!(env.q::<String>("SELECT last_error FROM action_queue").starts_with("network"));
}

#[tokio::test(flavor = "multi_thread")]
async fn unauthorized_waits_for_sign_in() {
    let env = common::env().await;
    Mock::given(method("PATCH")).respond_with(ResponseTemplate::new(401)).mount(&env.server).await;
    env.engine.enqueue(close(1)).await.unwrap();
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
    assert_eq!(env.q::<i64>("SELECT attempts FROM action_queue"), 0);
    assert!(env.engine.token().is_none());
    assert!(!env.engine.auth_state().await.unwrap().signed_in);
}

#[tokio::test(flavor = "multi_thread")]
async fn newer_action_supersedes_unsent_one_and_keeps_confirmed_value() {
    let env = common::env().await;
    let first = env.engine.enqueue(close(1)).await.unwrap();
    let second = env.engine.enqueue(Action::SetState { issue_id: 1, state: IssueState::Open }).await.unwrap();
    assert_ne!(first, second);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 1);
    assert_eq!(env.q::<i64>("SELECT action_id FROM pending_fields"), second);
    assert_eq!(env.q::<String>("SELECT old_value_json FROM pending_fields"), "\"open\"");

    // An in-flight action is kept; only ownership moves.
    env.db.write(|c| c.execute("UPDATE action_queue SET in_flight = 1", [])).unwrap();
    let third = env.engine.enqueue(close(1)).await.unwrap();
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 2);
    assert_eq!(env.q::<i64>("SELECT action_id FROM pending_fields"), third);
}

#[tokio::test(flavor = "multi_thread")]
async fn labels_and_assignees_roll_back_to_old_sets() {
    let env = common::env().await;
    Mock::given(method("PUT"))
        .and(path("/repos/o/r/issues/1/labels"))
        .and(body_partial_json(json!({ "labels": ["docs"] })))
        .respond_with(ResponseTemplate::new(404))
        .mount(&env.server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/1"))
        .and(body_partial_json(json!({ "assignees": ["alice"] })))
        .respond_with(ResponseTemplate::new(422))
        .mount(&env.server)
        .await;
    env.engine.enqueue(Action::SetLabels { issue_id: 1, label_ids: vec![101] }).await.unwrap();
    env.engine.enqueue(Action::SetAssignees { issue_id: 1, user_ids: vec![11] }).await.unwrap();
    assert_eq!(env.q::<i64>("SELECT label_id FROM issue_labels"), 101);
    assert_eq!(env.q::<i64>("SELECT user_id FROM issue_assignees"), 11);
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<i64>("SELECT label_id FROM issue_labels"), 100);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM issue_assignees"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue WHERE state = 'failed'"), 2);
}

/// Issue 1 has label 100. The user adds 101; then 100 is deleted on GitHub.
#[tokio::test(flavor = "multi_thread")]
async fn a_label_change_goes_out_without_a_deleted_label() {
    let env = common::env().await;
    Mock::given(method("PUT"))
        .and(path("/repos/o/r/issues/1/labels"))
        .and(wiremock::matchers::body_json(json!({ "labels": ["docs"] })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&env.server)
        .await;
    env.engine.enqueue(Action::SetLabels { issue_id: 1, label_ids: vec![100, 101] }).await.unwrap();
    env.db.write(|c| c.execute("DELETE FROM labels WHERE id = 100", [])).unwrap();
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
    assert_eq!(env.q::<String>("SELECT json_group_array(label_id) FROM issue_labels"), "[101]");
}

/// Issue 1 has label 100. It is deleted on GitHub while a change waits that
/// replaces it, or that adds another one to it.
#[tokio::test(flavor = "multi_thread")]
async fn labels_roll_back_without_a_deleted_one() {
    for label_ids in [vec![101], vec![100, 101]] {
        let env = common::env().await;
        Mock::given(method("PUT"))
            .and(path("/repos/o/r/issues/1/labels"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&env.server)
            .await;
        Mock::given(method("POST"))
            .and(path("/repos/o/r/issues/1/comments"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 555 })))
            .expect(1)
            .mount(&env.server)
            .await;
        env.engine.enqueue(Action::SetLabels { issue_id: 1, label_ids }).await.unwrap();
        env.engine.enqueue(Action::Comment { issue_id: 1, body_md: "hi".into() }).await.unwrap();
        env.db.write(|c| c.execute("DELETE FROM labels WHERE id = 100", [])).unwrap();

        assert_eq!(env.engine.process_actions().await.unwrap(), 2, "the comment after it goes out");
        assert_eq!(env.q::<i64>("SELECT count(*) FROM issue_labels"), 0);
        assert_eq!(env.q::<String>("SELECT json_group_array(kind || ' ' || state) FROM action_queue"), "[\"set_labels failed\"]");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn review_with_inline_comment_is_local_then_removed_on_failure() {
    let env = common::env().await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/pulls/2/reviews"))
        .and(body_partial_json(json!({
            "event": "REQUEST_CHANGES",
            "commit_id": "h0",
            "comments": [{ "path": "src/a.rs", "line": 5, "side": "RIGHT", "start_line": 4 }]
        })))
        .respond_with(ResponseTemplate::new(422))
        .expect(1)
        .mount(&env.server)
        .await;
    env.engine
        .enqueue(Action::SubmitReview {
            pr_id: 2,
            event: ReviewEvent::RequestChanges,
            body_md: "fix <this>".into(),
            comments: vec![DraftReviewComment {
                path: "src/a.rs".into(),
                side: DiffSide::Right,
                line: 5,
                start_line: Some(4),
                body_md: "here".into(),
            }],
        })
        .await
        .unwrap();
    assert_eq!(env.q::<String>("SELECT body_md FROM reviews"), "fix <this>");
    assert_eq!(env.q::<Option<String>>("SELECT body_html FROM reviews"), None);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM review_threads WHERE id < 0"), 1);
    assert_eq!(env.q::<i64>("SELECT review_id FROM review_comments"), -1);
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<i64>("SELECT count(*) FROM reviews"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM review_threads WHERE id < 0"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM review_comments"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_actions_use_graphql() {
    let env = common::env().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("resolveReviewThread"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "resolveReviewThread": { "thread": { "isResolved": true } } } })))
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_string_contains("addPullRequestReviewThreadReply"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "errors": [{ "message": "nope" }] })))
        .expect(1)
        .mount(&env.server)
        .await;
    env.engine.enqueue(Action::ResolveThread { thread_id: 50, resolved: true }).await.unwrap();
    env.engine.enqueue(Action::ReplyThread { thread_id: 50, body_md: "ok".into() }).await.unwrap();
    assert_eq!(env.q::<i64>("SELECT count(*) FROM review_comments"), 1);
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<i64>("SELECT is_resolved FROM review_threads WHERE id = 50"), 1);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM review_comments"), 0);
    assert_eq!(env.q::<String>("SELECT last_error FROM action_queue"), "GitHub 422: nope");
}

#[tokio::test(flavor = "multi_thread")]
async fn notification_and_merge_actions() {
    let env = common::env().await;
    Mock::given(method("PATCH"))
        .and(path("/notifications/threads/9000"))
        .respond_with(ResponseTemplate::new(205))
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/repos/o/r/pulls/2/merge"))
        .and(body_partial_json(json!({ "merge_method": "squash", "sha": "h0" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "merged": true })))
        .expect(1)
        .mount(&env.server)
        .await;
    env.engine.enqueue(Action::NotificationRead { id: "9000".into() }).await.unwrap();
    env.engine.enqueue(Action::Merge { pr_id: 2, method: fl_types::MergeMethod::Squash }).await.unwrap();
    assert_eq!(env.q::<i64>("SELECT unread FROM notifications"), 0);
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 2"), "merged");
    assert_eq!(env.engine.process_actions().await.unwrap(), 2);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 2"), "merged");
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_actions_are_rejected_without_changes() {
    let env = common::env().await;
    let bad = [
        Action::Comment { issue_id: 1, body_md: "  ".into() },
        Action::Comment { issue_id: 999, body_md: "x".into() },
        Action::SetLabels { issue_id: 1, label_ids: vec![200] },
        Action::SetAssignees { issue_id: 1, user_ids: vec![999] },
        Action::SetState { issue_id: 1, state: IssueState::Merged },
        Action::Merge { pr_id: 1, method: fl_types::MergeMethod::Merge },
        Action::SubmitReview { pr_id: 2, event: ReviewEvent::Comment, body_md: String::new(), comments: vec![] },
        Action::ResolveThread { thread_id: 7, resolved: true },
        Action::NotificationDone { id: "abc".into() },
    ];
    for a in bad {
        let r = env.engine.enqueue(a.clone()).await;
        assert!(matches!(r, Err(Error::Invalid(_))), "{a:?} -> {r:?}");
    }
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM pending_fields"), 0);
}

fn done(id: &str) -> Action {
    Action::NotificationDone { id: id.into() }
}

#[tokio::test(flavor = "multi_thread")]
async fn enqueue_all_skips_a_bad_action_and_retry_all_discard_all_cover_the_failed_list() {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO notifications (id, repo_id, subject_type, issue_id, title, reason, unread, updated_at)
                 VALUES ('9001', 1, 'Issue', 1, 'Another', 'mention', 1, 100);",
            )
        })
        .unwrap();
    Mock::given(method("DELETE"))
        .and(path("/notifications/threads/9000"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&env.server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/notifications/threads/9001"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({ "message": "Validation Failed" })))
        .expect(2)
        .mount(&env.server)
        .await;

    // 9999 is gone (sync dropped it): left out, the others go in.
    let batch = env.engine.enqueue_all(vec![done("9000"), done("9999"), done("9001")]).await.unwrap();
    assert_eq!(batch.ids.len(), 2);
    assert_eq!(batch.failed, 1);
    assert!(batch.first_error.as_deref().unwrap().contains("not found"), "{batch:?}");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 2);
    assert_eq!(env.q::<i64>("SELECT sum(done) FROM notifications"), 2);
    // One write, one change event.
    assert_eq!(env.emits(Scope::INBOX), 1);

    assert_eq!(env.engine.process_actions().await.unwrap(), 2);
    assert_eq!(env.engine.status().await.unwrap().failed_actions, 1);
    assert_eq!(env.q::<i64>("SELECT done FROM notifications WHERE id = '9001'"), 0);

    // Retry all re-applies the change and queues it again.
    env.engine.retry_all().await.unwrap();
    assert_eq!(env.q::<i64>("SELECT done FROM notifications WHERE id = '9001'"), 1);
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.engine.status().await.unwrap().failed_actions, 1);

    env.engine.discard_all().await.unwrap();
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
    assert_eq!(env.q::<i64>("SELECT done FROM notifications WHERE id = '9001'"), 0);
}

/// Bench `optimistic_action_network_wait_ms`: enqueue + reading the
/// optimistic row must not wait on the network, even while the worker is
/// blocked on a slow GitHub answer.
#[tokio::test(flavor = "multi_thread")]
async fn optimistic_apply_does_not_wait_on_network() {
    let env = common::env().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 1 })).set_delay(Duration::from_secs(3)))
        .mount(&env.server)
        .await;
    env.engine.enqueue(Action::Comment { issue_id: 1, body_md: "slow".into() }).await.unwrap();
    let engine = env.engine.clone();
    let worker = tokio::spawn(async move { engine.process_actions().await });
    tokio::time::sleep(Duration::from_millis(100)).await;

    let t = Instant::now();
    env.engine.enqueue(close(1)).await.unwrap();
    let state: String = env.q("SELECT state FROM issues WHERE id = 1");
    let ms = t.elapsed().as_millis();
    assert_eq!(state, "closed");
    println!("optimistic_action_network_wait_ms = {ms}");
    assert!(ms < 500, "enqueue waited {ms} ms");
    assert!(!worker.is_finished());
    worker.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rejected_merge_in_a_batch_rolls_back_and_the_rest_still_merge() {
    let env = common::env().await;
    env.db
        .write(|c| {
            c.execute_batch(
                "INSERT INTO issues (id, node_id, repo_id, number, is_pr, state, title, created_at, updated_at)
                   VALUES (3, 'P3', 1, 3, 1, 'open', 'Bump b', 0, 0), (4, 'P4', 1, 4, 1, 'open', 'Bump c', 0, 0);
                 INSERT INTO pr_details (issue_id, base_ref, head_ref, base_oid, head_oid)
                   VALUES (3, 'main', 'b', 'b0', 'h3'), (4, 'main', 'c', 'b0', 'h4');",
            )
        })
        .unwrap();
    for (n, status) in [(2, 200), (3, 405), (4, 200)] {
        let body = if status == 200 { json!({ "merged": true }) } else { json!({ "message": "Pull Request is not mergeable" }) };
        Mock::given(method("PUT"))
            .and(path(format!("/repos/o/r/pulls/{n}/merge")))
            .respond_with(ResponseTemplate::new(status).set_body_json(body))
            .expect(1)
            .mount(&env.server)
            .await;
    }
    let merge = |pr_id| Action::Merge { pr_id, method: fl_types::MergeMethod::Squash };
    let batch = env.engine.enqueue_all(vec![merge(2), merge(3), merge(4)]).await.unwrap();
    assert_eq!(batch.ids.len(), 3);
    let progress = env.engine.progress(batch.ids.clone()).await.unwrap();
    assert_eq!(progress.pending, 3);

    assert_eq!(env.engine.process_actions().await.unwrap(), 3);
    let state = |id: i64| env.q::<String>(&format!("SELECT state FROM issues WHERE id = {id}"));
    assert_eq!((state(2), state(3), state(4)), ("merged".into(), "open".into(), "merged".into()));
    let progress = env.engine.progress(batch.ids).await.unwrap();
    assert_eq!((progress.pending, progress.failed), (0, 1));
    assert!(progress.first_error.unwrap().contains("not mergeable"));
}

/// A proxy answered for GitHub, which knows nothing of the change.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_waits_when_the_answer_is_not_json() {
    let env = common::env().await;
    let page = ResponseTemplate::new(200).set_body_raw("<html>Sign in to the network</html>", "text/html");
    Mock::given(wiremock::matchers::any()).respond_with(page).mount(&env.server).await;
    env.engine.enqueue(close(1)).await.unwrap();
    env.engine.process_actions().await.unwrap();
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "closed");
}

/// Each kind of text the user can send, the request that sends it, and how
/// GitHub shows it. The one of the review also has a comment on a line.
fn texts() -> [(Action, &'static str, serde_json::Value); 3] {
    let inline = DraftReviewComment { path: "src/a.rs".into(), side: DiffSide::Right, line: 3, start_line: None, body_md: "nit".into() };
    [
        (
            Action::Comment { issue_id: 1, body_md: "hi\nyou".into() },
            "/repos/o/r/issues/1/comments",
            json!({ "databaseId": 700, "viewerDidAuthor": true, "body": "hi\r\nyou", "bodyHTML": "<p>hi</p>" }),
        ),
        (
            Action::SubmitReview { pr_id: 2, event: ReviewEvent::Approve, body_md: String::new(), comments: vec![inline] },
            "/repos/o/r/pulls/2/reviews",
            json!({ "databaseId": 700, "viewerDidAuthor": true, "body": "", "state": "APPROVED",
                    "comments": { "nodes": [{ "path": "src/a.rs", "body": "nit" }] } }),
        ),
        (
            Action::ReplyThread { thread_id: 50, body_md: "ok".into() },
            "addPullRequestReviewThreadReply",
            json!({ "databaseId": 700, "viewerDidAuthor": true, "body": "ok", "bodyHTML": "<p>ok</p>" }),
        ),
    ]
}

/// GitHub took the text and gave it this id.
fn took(id: i64) -> ResponseTemplate {
    let reply = json!({ "addPullRequestReviewThreadReply": { "comment": { "databaseId": id } } });
    ResponseTemplate::new(200).set_body_json(json!({ "id": id, "data": reply }))
}

fn answer(sends: &str, answer: ResponseTemplate) -> Mock {
    match sends.starts_with('/') {
        true => Mock::given(method("POST")).and(path(sends)).respond_with(answer),
        false => Mock::given(method("POST")).and(body_string_contains(sends)).respond_with(answer),
    }
}

/// The first answer to `sends` is lost. After it GitHub shows `shown`.
async fn lose_the_answer(env: &common::Env, sends: &str, shown: &[serde_json::Value]) {
    let lost = ResponseTemplate::new(200).set_body_raw("<html>", "text/html");
    answer(sends, lost).up_to_n_times(1).mount(&env.server).await;
    answer(sends, took(701)).mount(&env.server).await;
    Mock::given(method("POST"))
        .and(body_string_contains("viewerDidAuthor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": { "node": { "texts": { "nodes": shown } } } })))
        .mount(&env.server)
        .await;
}

/// How often the request `sends` went out.
async fn sent(env: &common::Env, sends: &str) -> usize {
    let requests = env.server.received_requests().await.unwrap();
    requests.iter().filter(|r| r.url.path() == sends || String::from_utf8_lossy(&r.body).contains(sends)).count()
}

/// GitHub's comment, review and reply with this id are in the database.
fn add_texts(env: &common::Env, id: i64) {
    let sql = format!(
        "INSERT INTO comments (id, issue_id, body_html, created_at, updated_at) VALUES ({id}, 1, '<p>hi</p>', 0, 0);
         INSERT INTO reviews (id, pr_id, state, submitted_at) VALUES ({id}, 2, 'APPROVED', 0);
         INSERT INTO review_comments (id, thread_id, body_md, created_at) VALUES ({id}, 50, 'x', 0);"
    );
    env.db.write(|c| c.execute_batch(&sql)).unwrap();
}

fn all_due(env: &common::Env) {
    env.db.write(|c| c.execute_batch("UPDATE action_queue SET next_attempt_at = 0")).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_github_has_is_not_sent_again() {
    for (action, sends, shown) in texts() {
        let env = common::env().await;
        lose_the_answer(&env, sends, &[shown]).await;
        env.engine.enqueue(action.clone()).await.unwrap();
        env.engine.process_actions().await.unwrap();
        assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending", "{action:?}");
        // Sync read it before the next try.
        add_texts(&env, 700);
        all_due(&env);
        env.engine.process_actions().await.unwrap();
        assert_eq!(sent(&env, sends).await, 1, "{action:?}");
        assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0, "{action:?}");
        if let Action::Comment { .. } = action {
            assert_eq!(env.q::<String>("SELECT group_concat(id || body_html) FROM comments"), "700<p>hi</p>");
        }
        // The tray says that it was sent.
        let tasks = env.engine.tasks().await.unwrap();
        assert!(tasks.iter().any(|t| matches!(t.state, TaskState::Over { .. })), "{action:?}: {tasks:?}");
    }
}

/// What GitHub shows is by someone else, is another text, or was there before.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_that_github_does_not_have_is_sent_again() {
    for (action, sends, shown) in texts() {
        let env = common::env().await;
        add_texts(&env, 600);
        let but = |key: &str, value: serde_json::Value| {
            let mut other = shown.clone();
            other[key] = value;
            other
        };
        let others = [but("viewerDidAuthor", json!(false)), but("body", json!("another")), but("databaseId", json!(600))];
        lose_the_answer(&env, sends, &others).await;
        env.engine.enqueue(action.clone()).await.unwrap();
        env.engine.process_actions().await.unwrap();
        all_due(&env);
        env.engine.process_actions().await.unwrap();
        assert_eq!(sent(&env, sends).await, 2, "{action:?}");
        assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0, "{action:?}");
    }
}

/// The same text twice: the first one on GitHub is not the second one.
#[tokio::test(flavor = "multi_thread")]
async fn an_equal_text_sent_before_does_not_stand_for_a_lost_one() {
    for (action, sends, shown) in texts() {
        let env = common::env().await;
        answer(sends, took(700)).up_to_n_times(1).mount(&env.server).await;
        lose_the_answer(&env, sends, &[shown]).await;
        for _ in 0..2 {
            env.engine.enqueue(action.clone()).await.unwrap();
            env.engine.process_actions().await.unwrap();
        }
        all_due(&env);
        env.engine.process_actions().await.unwrap();
        assert_eq!(sent(&env, sends).await, 3, "{action:?}");
        // The local rows have GitHub's ids, also where a comment names its review.
        let (table, id) = match &action {
            Action::Comment { .. } => ("comments", "id"),
            Action::SubmitReview { .. } => ("review_comments", "review_id"),
            _ => ("review_comments", "id"),
        };
        let ids = format!("SELECT group_concat(id) FROM (SELECT {id} AS id FROM {table} ORDER BY 1)");
        assert_eq!(env.q::<String>(&ids), "700,701", "{action:?}");
    }
}

/// The app ends after GitHub took the comment and before its answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_comment_is_not_sent_again_after_a_crash() {
    let env = common::env().await;
    let [(action, sends, shown), ..] = texts();
    let slow = ResponseTemplate::new(201).set_body_json(json!({ "id": 700 })).set_delay(Duration::from_secs(30));
    Mock::given(method("POST")).and(path(sends)).respond_with(slow).with_priority(1).mount(&env.server).await;
    env.engine.enqueue(action).await.unwrap();
    let engine = env.engine.clone();
    let pass = tokio::spawn(async move { engine.process_actions().await });
    while sent(&env, sends).await == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    pass.abort();
    env.db.write(|c| fl_sync::queue::reset_in_flight(c)).unwrap();

    lose_the_answer(&env, sends, &[shown]).await;
    env.engine.process_actions().await.unwrap();
    assert_eq!(sent(&env, sends).await, 1);
    assert_eq!(env.q::<i64>("SELECT id FROM comments"), 700);
}

/// Only an answer to the question tells whether GitHub has the comment.
#[tokio::test(flavor = "multi_thread")]
async fn a_comment_waits_while_github_does_not_say_if_it_has_it() {
    let env = common::env().await;
    let [(action, sends, _), ..] = texts();
    Mock::given(method("POST")).respond_with(ResponseTemplate::new(502)).mount(&env.server).await;
    env.engine.enqueue(action).await.unwrap();
    for _ in 0..3 {
        env.engine.process_actions().await.unwrap();
        all_due(&env);
    }
    assert_eq!(sent(&env, sends).await, 1);
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
}

/// Every row an action can touch, as text.
fn rows(env: &common::Env) -> Vec<String> {
    let tables = [
        "issues", "issue_labels", "issue_assignees", "comments", "reviews", "review_threads", "review_comments",
        "notifications", "pending_fields", "action_queue", "search_docs",
    ];
    env.db
        .read(|c| {
            let mut out = Vec::new();
            for table in tables {
                let mut stmt = c.prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))?;
                let columns = stmt.column_count();
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    let row: Vec<_> = (0..columns).map(|i| r.get_ref(i).map(|v| format!("{v:?}"))).collect::<Result<_, _>>()?;
                    out.push(format!("{table}: {}", row.join(", ")));
                }
            }
            Ok(out)
        })
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_takes_back_a_waiting_change_of_each_kind() {
    let env = common::env().await;
    let inline = DraftReviewComment { path: "src/a.rs".into(), side: DiffSide::Right, line: 3, start_line: None, body_md: "nit".into() };
    let review = Action::SubmitReview { pr_id: 2, event: ReviewEvent::Comment, body_md: "so".into(), comments: vec![inline] };
    let kinds = [
        (Action::Comment { issue_id: 1, body_md: "hi".into() }, vec![1]),
        (close(1), vec![1]),
        (Action::SetLabels { issue_id: 1, label_ids: vec![101] }, vec![1]),
        (Action::SetAssignees { issue_id: 1, user_ids: vec![11] }, vec![1]),
        (review, vec![2]),
        (Action::ReplyThread { thread_id: 50, body_md: "ok".into() }, vec![2]),
        (Action::ResolveThread { thread_id: 50, resolved: true }, vec![2]),
        (Action::Merge { pr_id: 2, method: fl_types::MergeMethod::Squash }, vec![2]),
        (Action::NotificationRead { id: "9000".into() }, vec![]),
        (done("9000"), vec![]),
    ];
    env.db.write(|c| fl_search::index_issue(c, 1)).unwrap();
    let before = rows(&env);
    for (action, items) in kinds {
        let id = env.engine.enqueue(action.clone()).await.unwrap();
        assert_ne!(rows(&env), before, "{action:?}");
        let cancelled = env.engine.cancel(vec![id]).await.unwrap().expect("it waited");
        assert_eq!(format!("{:?}", cancelled.actions), format!("{:?}", [&action]));
        assert_eq!(cancelled.items, items, "{action:?}");
        assert_eq!(rows(&env), before, "{action:?}");
        assert_eq!(env.engine.process_actions().await.unwrap(), 0);
    }
    assert!(env.server.received_requests().await.unwrap().is_empty());
}

/// The app also hides a row that is marked done until its thread moves.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_of_done_shows_the_notification_again() {
    let env = common::env().await;
    let before = rows(&env);
    env.db.write(|c| fl_db::queries::inbox::set_done(c, "9000", 200)).unwrap();
    let id = env.engine.enqueue(done("9000")).await.unwrap();
    assert!(env.engine.cancel(vec![id]).await.unwrap().is_some());
    assert_eq!(rows(&env), before);
}

/// The same when GitHub refuses it. `Try again` hides the row again.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_done_shows_the_notification_again() {
    let env = common::env().await;
    Mock::given(method("DELETE"))
        .and(path("/notifications/threads/9000"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({ "message": "Validation Failed" })))
        .mount(&env.server)
        .await;
    let in_inbox = || env.q::<i64>(&format!("SELECT count(*) FROM notifications n WHERE {}", fl_db::queries::inbox::IN_INBOX));
    assert_eq!(in_inbox(), 1);
    env.db.write(|c| fl_db::queries::inbox::set_done(c, "9000", 200)).unwrap();
    let id = env.engine.enqueue(done("9000")).await.unwrap();
    assert_eq!(in_inbox(), 0);
    env.engine.process_actions().await.unwrap();
    assert_eq!(in_inbox(), 1);
    env.engine.retry(id).await.unwrap();
    assert_eq!(in_inbox(), 0);
}

/// Sync may index the local comment while it waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_comment_leaves_the_search() {
    let env = common::env().await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/1/comments"))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({ "message": "Validation Failed" })))
        .mount(&env.server)
        .await;
    let found = || env.q::<i64>("SELECT count(*) FROM search_fts WHERE search_fts MATCH 'zebra'");
    env.engine.enqueue(Action::Comment { issue_id: 1, body_md: "zebra".into() }).await.unwrap();
    env.db.write(|c| fl_search::index_issue(c, 1)).unwrap();
    assert_eq!(found(), 1);
    env.engine.process_actions().await.unwrap();
    assert_eq!(found(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_does_not_touch_a_change_that_is_being_sent() {
    let env = common::env().await;
    let id = env.engine.enqueue(close(1)).await.unwrap();
    env.db.write(|c| c.execute("UPDATE action_queue SET in_flight = 1", [])).unwrap();
    let before = rows(&env);
    assert!(env.engine.cancel(vec![id]).await.unwrap().is_none());
    assert_eq!(rows(&env), before);
    // Nor one GitHub refused (`Discard` is for that), nor one it has.
    env.db.write(|c| c.execute("UPDATE action_queue SET in_flight = 0, state = 'failed'", [])).unwrap();
    assert!(env.engine.cancel(vec![id]).await.unwrap().is_none());
    env.engine.discard(id).await.unwrap();
    assert!(env.engine.cancel(vec![id]).await.unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_of_a_newer_change_goes_back_to_what_github_has() {
    let env = common::env().await;
    let labels = |label_ids| Action::SetLabels { issue_id: 1, label_ids };
    env.engine.enqueue(labels(vec![100, 101])).await.unwrap();
    let newer = env.engine.enqueue(labels(vec![101])).await.unwrap();
    assert!(env.engine.cancel(vec![newer]).await.unwrap().is_some());
    assert_eq!(env.q::<String>("SELECT json_group_array(label_id) FROM issue_labels"), "[100]");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
}

/// Two waiting changes of one item: taking back the first leaves the other.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_leaves_the_other_changes_of_the_item() {
    let env = common::env().await;
    let comment = env.engine.enqueue(Action::Comment { issue_id: 1, body_md: "hi".into() }).await.unwrap();
    env.engine.enqueue(close(1)).await.unwrap();
    assert!(env.engine.cancel(vec![comment]).await.unwrap().is_some());
    assert_eq!(env.q::<i64>("SELECT count(*) FROM comments"), 0);
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "closed");
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 1);
}

/// `n` more notifications, 9001 and up.
fn more_notifications(env: &common::Env, n: i64) {
    let insert = "INSERT INTO notifications (id, repo_id, subject_type, issue_id, title, reason, unread, updated_at)
                  VALUES (?1, 1, 'Issue', 1, 'Another', 'mention', 1, 100)";
    env.db.write(|c| (1..=n).try_for_each(|i| c.execute(insert, [(9000 + i).to_string()]).map(drop))).unwrap();
}

/// `(title of its first action, place, sent, total, state)` of each task.
fn brief(tasks: &[Task]) -> Vec<(String, &str, u32, u32, String)> {
    let name = |t: &Task| match &t.what {
        TaskOf::Change { action: None, .. } => "unreadable".to_owned(),
        TaskOf::Change { action, .. } => serde_json::to_value(action).unwrap()["kind"].as_str().unwrap().to_owned(),
        TaskOf::Source(source) => format!("{source:?}"),
    };
    let state = |t: &Task| match &t.state {
        TaskState::Over { .. } => "over".to_owned(),
        TaskState::Refused(SyncError::Other(why)) => why.clone(),
        other => format!("{other:?}").to_lowercase(),
    };
    tasks.iter().map(|t| (name(t), t.place.as_str(), t.sent, t.total, state(t))).collect()
}

fn ids(task: &Task) -> Vec<i64> {
    let TaskOf::Change { ids, .. } = &task.what else { panic!("{task:?}") };
    ids.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_is_a_task_until_it_was_sent() {
    let env = common::env().await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/1/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 555 })).set_delay(Duration::from_millis(400)))
        .mount(&env.server)
        .await;
    env.engine.enqueue(Action::Comment { issue_id: 1, body_md: "hi".into() }).await.unwrap();
    let task = |state: &str, sent| vec![("comment".to_owned(), "r #1", sent, 1, state.to_owned())];
    assert_eq!(brief(&env.engine.tasks().await.unwrap()), task("waits", 0));

    env.take_emitted();
    let engine = env.engine.clone();
    let worker = tokio::spawn(async move { engine.process_actions().await });
    // The worker reports that it began, so the tray can show it.
    while env.emits(Scope::SYNC) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(brief(&env.engine.tasks().await.unwrap()), task("runs", 0));
    worker.await.unwrap().unwrap();
    assert_eq!(brief(&env.engine.tasks().await.unwrap()), task("over", 1));
}

/// Another version of the app can queue an action that this one does not know.
/// Here it closed issue 1, and a comment waits after it.
async fn unreadable_then_comment(env: &common::Env) {
    env.engine.enqueue(close(1)).await.unwrap();
    env.db.write(|c| c.execute("UPDATE action_queue SET kind = 'later', payload_json = '{\"kind\":\"later\"}'", [])).unwrap();
    env.engine.enqueue(Action::Comment { issue_id: 1, body_md: "hi".into() }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_change_does_not_hide_the_other_tasks() {
    let env = common::env().await;
    unreadable_then_comment(&env).await;
    assert_eq!(brief(&env.engine.tasks().await.unwrap()), [("comment".into(), "r #1", 0, 1, "waits".into())]);
}

/// It cannot be sent, so it fails like one that GitHub refused.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_change_does_not_block_the_others() {
    let env = common::env().await;
    Mock::given(method("POST"))
        .and(path("/repos/o/r/issues/1/comments"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": 555 })))
        .expect(1)
        .mount(&env.server)
        .await;
    unreadable_then_comment(&env).await;
    env.take_emitted();

    assert_eq!(env.engine.process_actions().await.unwrap(), 2);
    assert_eq!(env.q::<String>("SELECT state FROM issues WHERE id = 1"), "open", "undone here");
    assert_eq!(env.emits(Scope::ISSUES), 2, "one for each change");
    let tasks = env.engine.tasks().await.unwrap();
    let why = "This version of Forkline cannot read this change";
    assert_eq!(brief(&tasks), [("unreadable".into(), "r #1", 0, 1, why.into()), ("comment".into(), "r #1", 1, 1, "over".into())]);

    // The newer version can still send it.
    let id = ids(&tasks[0])[0];
    assert!(env.engine.retry(id).await.is_err());
    assert_eq!(env.q::<String>("SELECT payload_json FROM action_queue WHERE state = 'failed'"), "{\"kind\":\"later\"}");
    env.engine.discard(id).await.unwrap();
    assert_eq!(env.engine.status().await.unwrap().failed_actions, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_made_in_one_go_are_one_task() {
    let env = common::env().await;
    more_notifications(&env, 3);
    let answers = [("9000", 204), ("9001", 204), ("9002", 422), ("9003", 204)];
    for (id, status) in answers {
        Mock::given(method("DELETE"))
            .and(path(format!("/notifications/threads/{id}")))
            .respond_with(ResponseTemplate::new(status).set_body_json(json!({ "message": "no" })))
            .mount(&env.server)
            .await;
    }
    let batch = env.engine.enqueue_all(answers.map(|(id, _)| done(id)).to_vec()).await.unwrap();
    let tasks = env.engine.tasks().await.unwrap();
    assert_eq!(brief(&tasks), [("notification_done".into(), "An issue", 0, 4, "waits".into())]);
    assert_eq!(ids(&tasks[0]), batch.ids);
    let key = tasks[0].key.clone();

    // Two are sent, then the connection goes.
    env.db.write(|c| c.execute("UPDATE action_queue SET next_attempt_at = next_attempt_at + 900 WHERE id > ?1", [batch.ids[1]])).unwrap();
    env.engine.process_actions().await.unwrap();
    let tasks = env.engine.tasks().await.unwrap();
    assert_eq!(brief(&tasks), [("notification_done".into(), "Another", 2, 4, "waits".into())]);
    assert_eq!(tasks[0].key, key, "still the same task");
    // Only what nothing was sent of can be taken back.
    assert!(env.engine.cancel(batch.ids.clone()).await.unwrap().is_none());
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 2);

    env.db.write(|c| c.execute("UPDATE action_queue SET next_attempt_at = 0", [])).unwrap();
    env.engine.process_actions().await.unwrap();
    let tasks = env.engine.tasks().await.unwrap();
    let why = env.q::<String>("SELECT last_error FROM action_queue");
    assert_eq!(
        brief(&tasks),
        [("notification_done".into(), "Another", 0, 1, why), ("notification_done".into(), "An issue", 3, 3, "over".into())]
    );
    assert_eq!(ids(&tasks[0]), [batch.ids[2]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_takes_back_all_changes_made_in_one_go() {
    let env = common::env().await;
    more_notifications(&env, 2);
    let before = rows(&env);
    let batch = env.engine.enqueue_all(vec![done("9000"), done("9001"), done("9002")]).await.unwrap();
    assert_eq!(env.engine.cancel(batch.ids).await.unwrap().unwrap().actions.len(), 3);
    assert_eq!(rows(&env), before);
}
