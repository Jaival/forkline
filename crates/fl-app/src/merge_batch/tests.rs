use fl_types::Scope;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use gpui_kit::test::TestWindowExt as _;

use super::*;
use crate::test_support::{open_with, query_i64, wait_for, write};
use crate::workspace::Workspace;

/// Two green dependabot PRs on the viewer's member repo.
pub(crate) const SEED: &str = "
    INSERT INTO settings VALUES ('viewer', '{\"id\":1,\"login\":\"me\"}');
    INSERT INTO users(id, login, avatar_url) VALUES (1, 'me', 'https://a/u/1'), (3, 'dependabot', 'https://a/in/29110');
    INSERT INTO repos(id, node_id, owner, name, updated_at, pinned, member) VALUES (1,'R','o','a',0,1,1);
    INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at) VALUES
      (1,'P1',1,1,1,'open','Bump a',3,0,10), (2,'P2',1,2,1,'open','Bump b',3,0,20);
    INSERT INTO pr_details(issue_id,base_ref,head_ref,base_oid,head_oid,is_draft,check_state,mergeable) VALUES
      (1,'m','h','b','h1',0,'SUCCESS','MERGEABLE'), (2,'m','h','b','h2',0,'SUCCESS','MERGEABLE');";

/// A GitHub that answers every GraphQL call with 502 at once (a closed port
/// takes seconds to refuse on Windows) and rejects every merge. Keep the
/// runtime alive while it is used.
fn github() -> (tokio::runtime::Runtime, wiremock::MockServer) {
    use wiremock::matchers::{method, path};
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(async {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("POST"))
            .and(path("/graphql"))
            .respond_with(wiremock::ResponseTemplate::new(502))
            .mount(&server)
            .await;
        wiremock::Mock::given(method("PUT"))
            .respond_with(
                wiremock::ResponseTemplate::new(405)
                    .set_body_json(serde_json::json!({ "message": "Pull Request is not mergeable" })),
            )
            .mount(&server)
            .await;
        server
    });
    (rt, server)
}

type Opened = (AnyWindowHandle, Entity<Workspace>, Entity<MergeBatch>, (tokio::runtime::Runtime, wiremock::MockServer));

fn open_dialog(cx: &mut TestAppContext, dir: &std::path::Path, sql: &str) -> Opened {
    let gh = github();
    let (handle, ws) = open_with(cx, dir, sql, &gh.1.uri(), Some("test-token"));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open_merge_batch(vec![1, 2], window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    let dialog = cx.read(|cx| ws.read(cx).merge_batch().cloned()).expect("the dialog opens");
    (handle, ws, dialog, gh)
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn cancel_sends_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws, dialog, _gh) = open_dialog(cx, dir.path(), SEED);
    // GitHub fails: the dialog says so and keeps the cached rules.
    wait_for(cx, "the refresh ends", |cx| cx.read(|cx| !dialog.read(cx).refreshing()));
    assert_eq!(cx.read(|cx| dialog.read(cx).green_count()), 2);
    assert!(cx.read(|cx| dialog.read(cx).message.clone()).unwrap().starts_with("Could not check on GitHub"));
    click(cx, handle, "merge-batch-cancel");
    assert!(cx.read(|cx| ws.read(cx).merge_batch().is_none()));
    assert_eq!(query_i64(cx, "SELECT count(*) FROM action_queue"), 0);
}

#[gpui_kit::test]
fn confirm_queues_one_merge_per_green_pr_and_leaves_out_one_that_turned_red(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws, dialog, gh) = open_dialog(cx, dir.path(), SEED);
    // GitHub's answer for PR 2 (simulated): a check failed since the list was read.
    write(cx, "UPDATE pr_details SET check_state = 'FAILURE' WHERE issue_id = 2", Scope::PR);
    wait_for(cx, "the refresh ends", |cx| cx.read(|cx| !dialog.read(cx).refreshing()));
    wait_for(cx, "PR 2 is greyed out", |cx| cx.read(|cx| dialog.read(cx).green_count() == 1));
    let blocker = cx.read(|cx| dialog.read(cx).rows().iter().find(|r| r.issue_id == 2).unwrap().blocker.clone());
    assert_eq!(blocker.as_deref(), Some("Checks failed"));

    click(cx, handle, "merge-batch-method-squash");
    click(cx, handle, "merge-batch-confirm");
    assert!(cx.read(|cx| ws.read(cx).merge_batch().is_none()));
    wait_for(cx, "the merge is queued", |cx| query_i64(cx, "SELECT count(*) FROM action_queue WHERE kind = 'merge'") == 1);
    assert_eq!(query_i64(cx, "SELECT target_id FROM action_queue"), 1);
    assert_eq!(query_i64(cx, "SELECT count(*) FROM action_queue WHERE payload_json LIKE '%squash%'"), 1);
    assert_eq!(query_i64(cx, "SELECT count(*) FROM repo_merge_methods WHERE method = 'squash'"), 1);

    // Tests run the engine offline: send the queue once by hand.
    let engine = cx.read(|cx| crate::accounts::Accounts::active(cx).read(cx).sync().clone());
    assert_eq!(gh.0.block_on(engine.process_actions()).unwrap(), 1);

    // GitHub rejects it: the PR rolls back and one toast reports the batch.
    let footer = cx.read(|cx| ws.read(cx).sync_watch().clone());
    wait_for(cx, "the result toast", |cx| {
        cx.executor().advance_clock(PROGRESS_EVERY);
        cx.read(|cx| footer.read(cx).notice().is_some())
    });
    let notice = cx.read(|cx| footer.read(cx).notice().unwrap().to_string());
    assert!(notice.starts_with("Merged 0 of 1. 1 failed: "), "{notice}");
    assert!(notice.contains("not mergeable"), "{notice}");
    assert_eq!(query_i64(cx, "SELECT count(*) FROM issues WHERE id = 1 AND state = 'open'"), 1);
}

#[gpui_kit::test]
fn the_default_method_is_the_repos_last_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let seed = format!("{SEED} INSERT INTO repo_merge_methods VALUES (1, 'rebase');");
    let (_handle, _ws, dialog, _gh) = open_dialog(cx, dir.path(), &seed);
    assert_eq!(cx.read(|cx| dialog.read(cx).method), MergeMethod::Rebase);
}

#[test]
fn result_text_names_the_failures() {
    assert_eq!(result_text(1, 0, None), "Merged 1 pull request.");
    assert_eq!(result_text(7, 0, None), "Merged 7 pull requests.");
    assert_eq!(result_text(7, 2, Some("not mergeable")), "Merged 5 of 7. 2 failed: not mergeable");
}

/// A merge taken back in the tray is not one that went through.
#[gpui_kit::test]
fn a_cancelled_batch_is_not_reported_as_merged(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws, dialog, _gh) = open_dialog(cx, dir.path(), SEED);
    wait_for(cx, "the check on GitHub", |cx| cx.read(|cx| !dialog.read(cx).refreshing));
    click(cx, handle, "merge-batch-confirm");
    let queued = |cx: &mut TestAppContext| query_i64(cx, "SELECT count(*) FROM action_queue");
    wait_for(cx, "both queued", |cx| queued(cx) == 2);
    let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
    let ids = vec![query_i64(cx, "SELECT min(id) FROM action_queue"), query_i64(cx, "SELECT max(id) FROM action_queue")];
    cx.update(|cx| watch.update(cx, |watch, cx| watch.cancel(ids, cx)));
    wait_for(cx, "both cancelled", |cx| queued(cx) == 0);
    let until = std::time::Instant::now() + std::time::Duration::from_millis(300);
    while std::time::Instant::now() < until {
        cx.executor().advance_clock(PROGRESS_EVERY);
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(cx.read(|cx| watch.read(cx).notice().cloned()), None);
}

/// The merges go out also when the method cannot be saved for next time.
#[gpui_kit::test]
fn a_method_that_is_not_saved_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws, dialog, _gh) = open_dialog(cx, dir.path(), SEED);
    wait_for(cx, "the refresh ends", |cx| cx.read(|cx| !dialog.read(cx).refreshing()));
    let trigger = "CREATE TRIGGER t BEFORE INSERT ON repo_merge_methods BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    write(cx, trigger, Scope::REPOS);
    click(cx, handle, "merge-batch-confirm");
    wait_for(cx, "the merges are queued", |cx| query_i64(cx, "SELECT count(*) FROM action_queue") == 2);
    let notice = cx.read(|cx| ws.read(cx).sync_watch().read(cx).notice().map(|n| n.to_string())).unwrap_or_default();
    assert!(notice.starts_with("Cannot save the merge method: "), "{notice}");
}

/// The result of a batch is read from the account it was queued in, also
/// after a switch to another account.
#[gpui_kit::test]
fn the_report_stays_with_its_account_after_a_switch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (handle, ws, dialog, gh) = open_dialog(cx, dir.path(), SEED);
    wait_for(cx, "the refresh ends", |cx| cx.read(|cx| !dialog.read(cx).refreshing()));
    click(cx, handle, "merge-batch-confirm");
    wait_for(cx, "the merges are queued", |cx| query_i64(cx, "SELECT count(*) FROM action_queue") == 2);
    let engine = cx.read(|cx| crate::accounts::Accounts::active(cx).read(cx).sync().clone());
    let second = cx.update(|cx| {
        let second = crate::accounts::Accounts::open(other.path(), cx);
        crate::accounts::Accounts::set_active(second.clone(), cx);
        second
    });

    // GitHub rejects both. The toast counts them; the other account has none.
    assert_eq!(gh.0.block_on(engine.process_actions()).unwrap(), 2);
    let footer = cx.read(|cx| ws.read(cx).sync_watch().clone());
    wait_for(cx, "the result toast", |cx| {
        cx.executor().advance_clock(PROGRESS_EVERY);
        cx.read(|cx| footer.read(cx).notice().is_some())
    });
    let notice = cx.read(|cx| footer.read(cx).notice().unwrap().to_string());
    assert!(notice.starts_with("Merged 0 of 2. 2 failed: "), "{notice}");
    let queued = cx.read(|cx| second.read(cx).db().read(|c| c.query_row("SELECT count(*) FROM action_queue", [], |r| r.get::<_, i64>(0))));
    assert_eq!(queued.unwrap(), 0);
}
