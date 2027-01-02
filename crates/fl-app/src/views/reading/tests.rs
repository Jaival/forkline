use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext};
use fl_types::{CheckState, IssueState, ReviewEvent};
use rusqlite::Connection;

use super::*;
use crate::test_support::{active, cancel_change, click_now, drop_table, label, open_seeded, press_now};
use crate::view_ref::ViewRef;
use crate::views::list_view::ListView;
use crate::views::queue::{Queue, UNDO_DONE};
use crate::workspace::Workspace;

// Inbox order: 101 review request (PR 3), 102 mention (issue 1), 103 mention
// (read), 104 subscribed (issue 1), 105 release (no item), 106 PR 5 without
// `pr_details`. Thread ids are numeric, like GitHub's: the action queue parses them.
pub(super) const SEED: &str = "
    INSERT INTO users(id, login) VALUES (1, 'me'), (2, 'bob');
    INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1,'R','o','a',0), (2,'R','o','b',0);
    INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at) VALUES
      (1,'I',1,1,0,'open','an issue',1,0,10),
      (3,'I',2,1,1,'open','a pull request',2,0,30),
      (5,'I',2,2,1,'open','a pull request without details',2,0,20);
    INSERT INTO pr_details(issue_id,base_ref,head_ref,base_oid,head_oid,changed_files)
      VALUES (3,'main','topic','b1','h1',1);
    INSERT INTO comments(id,issue_id,author_id,body_md,created_at,updated_at) VALUES
      (1,1,2,'on the issue',1,1),
      (2,3,1,'on the pull request',1,1);
    INSERT INTO commits(repo_id,oid,headline,author_login,authored_at) VALUES (2,'h1','a commit','bob',0);
    INSERT INTO pr_commits(pr_id,oid,position) VALUES (3,'h1',0);
    INSERT INTO checks(id,repo_id,commit_oid,name,status,conclusion) VALUES (1,2,'h1','ci','COMPLETED','SUCCESS');
    INSERT INTO notifications(id,repo_id,subject_type,issue_id,title,reason,unread,done,updated_at) VALUES
      ('101',2,'PullRequest',3,'t','review_requested',1,0,50),
      ('102',1,'Issue',1,'t','mention',1,0,90),
      ('103',1,'Issue',1,'t','mention',0,0,80),
      ('104',1,'Issue',1,'t','subscribed',1,0,100),
      ('105',2,'Release',NULL,'t','subscribed',1,0,10),
      ('106',2,'PullRequest',5,'t','subscribed',1,0,5);";

pub(super) fn start(cx: &mut TestAppContext, dir: &std::path::Path) -> (AnyWindowHandle, Entity<Workspace>) {
    crate::test_support::start(cx, dir, SEED)
}

pub(super) fn panes(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) -> (Entity<Queue>, Entity<ReadingPane>) {
    let list = active::<ListView>(cx, handle, ws);
    cx.read(|cx| (list.read(cx).queue.clone(), list.read(cx).reading.clone()))
}

/// Press `j` until the queue selects `key`.
pub(super) fn select(cx: &mut TestAppContext, handle: AnyWindowHandle, queue: &Entity<Queue>, key: &str) {
    for _ in 0..10 {
        press_now(cx, handle, "j");
        if cx.read(|cx| queue.read(cx).selected_key() == Some(key)) {
            return;
        }
    }
    panic!("`j` never selected {key}");
}

/// Park until `done` holds. Work on the tokio runtime ends on another thread,
/// so one park may return before it lands.
pub(super) use crate::test_support::wait_for;

pub(super) fn read_db<T>(cx: &mut TestAppContext, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> T {
    cx.update(|cx| crate::accounts::Accounts::active(cx).read(cx).db().read(f).unwrap())
}

fn viewed(cx: &mut TestAppContext, id: i64) -> Option<i64> {
    read_db(cx, |c| c.query_row("SELECT last_viewed_at FROM issues WHERE id = ?1", [id], |r| r.get(0)))
}

fn actions(cx: &mut TestAppContext) -> Vec<(String, String)> {
    read_db(cx, |c| {
        c.prepare("SELECT kind, payload_json FROM action_queue ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    })
}

pub(super) fn detail_id(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> Option<i64> {
    cx.read(|cx| reading.read(cx).shown.detail.as_ref().map(|d| d.row().id))
}

pub(super) fn is_pr_detail(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> bool {
    cx.read(|cx| matches!(reading.read(cx).shown.detail, Some(Detail::Pr(_))))
}

fn comment_count(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> Option<usize> {
    cx.read(|cx| match &reading.read(cx).shown.detail {
        Some(Detail::Issue { thread, .. }) => Some(thread.comments.len()),
        _ => None,
    })
}

pub(super) fn active_pane(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) -> Entity<ReadingPane> {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        ws.read(cx).active_view(window, cx).unwrap().downcast::<ReadingPane>().ok().unwrap()
    })
    .unwrap()
}

#[gpui_kit::test]
fn selecting_a_pull_request_loads_its_detail(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "101");
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    assert_eq!(detail_id(cx, &reading), Some(3));
    cx.read(|cx| assert_eq!(reading.read(cx).shown.tab, PaneTab::Conversation));
}

#[gpui_kit::test]
fn selecting_an_issue_loads_its_comments(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "102");
    wait_for(cx, "issue detail", |cx| comment_count(cx, &reading).is_some());
    assert_eq!(detail_id(cx, &reading), Some(1));
    assert_eq!(comment_count(cx, &reading), Some(1));
}

/// A notification can come before its item (sync plan, step 4).
#[gpui_kit::test]
fn the_item_of_a_selected_row_shows_when_it_arrives(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    crate::test_support::write(cx, "UPDATE notifications SET issue_id = NULL, subject_number = 1 WHERE id = '102'", Scope::INBOX);
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "102");
    cx.run_until_parked();
    cx.read(|cx| {
        let pane = reading.read(cx);
        assert!(pane.shown.detail.is_none());
        assert_eq!(pane.url().as_deref(), Some("https://github.com/o/a/issues/1"));
    });
    crate::test_support::write(cx, "UPDATE notifications SET issue_id = 1 WHERE id = '102'", Scope::INBOX | Scope::ISSUES | Scope::PR);
    wait_for(cx, "issue detail", |cx| detail_id(cx, &reading) == Some(1));
    cx.read(|cx| assert_eq!(queue.read(cx).selected_key(), Some("102")));
}

#[gpui_kit::test]
fn selecting_an_unread_item_sets_last_viewed_at(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, _) = panes(cx, handle, &ws);
    assert_eq!(viewed(cx, 1), None);
    select(cx, handle, &queue, "102");
    wait_for(cx, "last_viewed_at", |cx| viewed(cx, 1).is_some());
}

#[gpui_kit::test]
fn selecting_an_unread_inbox_row_marks_the_notification_read(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    // `101` is the first row; nothing before it is selected. It counts as
    // read once it stays selected for `READ_AFTER`.
    select(cx, handle, &queue, "101");
    cx.run_until_parked();
    assert!(actions(cx).is_empty());
    cx.executor().advance_clock(crate::views::list_view::READ_AFTER);
    let unread = |cx: &mut TestAppContext| {
        read_db(cx, |c| c.query_row("SELECT unread FROM notifications WHERE id = '101'", [], |r| r.get::<_, i64>(0)))
    };
    wait_for(cx, "notification read", |cx| unread(cx) == 0);
    let queued = actions(cx);
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].0, "notification_read");
    assert!(queued[0].1.contains("101"), "payload: {}", queued[0].1);
    // The queue reloads and shows the row as read.
    wait_for(cx, "row shown as read", |cx| cx.read(|cx| reading.read(cx).item.as_ref().is_some_and(|r| !r.unread)));
}

#[gpui_kit::test]
fn selecting_a_read_inbox_row_enqueues_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, _) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "103");
    // `101` and `102` were unread on the way, but j / k skimming marks
    // nothing; `103` is read already.
    cx.executor().advance_clock(crate::views::list_view::READ_AFTER);
    cx.run_until_parked();
    let queued = actions(cx);
    assert!(queued.is_empty(), "{queued:?}");
}

#[gpui_kit::test]
fn nothing_is_marked_at_launch(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_handle, _ws) = start(cx, dir.path());
    cx.run_until_parked();
    assert!(actions(cx).is_empty());
    for id in [1, 3, 5] {
        assert_eq!(viewed(cx, id), None);
    }
}

#[gpui_kit::test]
fn enter_on_a_pull_request_opens_a_reading_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    press_now(cx, handle, "j");
    press_now(cx, handle, "enter");
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    assert_eq!(detail_id(cx, &reading), Some(3));
}

#[gpui_kit::test]
fn enter_on_an_issue_opens_a_reading_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    press_now(cx, handle, "j");
    press_now(cx, handle, "j");
    press_now(cx, handle, "enter");
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "issue detail", |cx| comment_count(cx, &reading).is_some());
    assert_eq!(detail_id(cx, &reading), Some(1));
}

#[gpui_kit::test]
fn a_tab_for_an_unknown_pull_request_is_missing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: 999 }, window, cx));
    })
    .unwrap();
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "missing", |cx| cx.read(|cx| reading.read(cx).shown.missing));
    cx.read(|cx| assert!(reading.read(cx).shown.detail.is_none()));
}

#[gpui_kit::test]
fn a_failed_read_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    drop_table(cx, "comments");
    select(cx, handle, &queue, "102");
    wait_for(cx, "the failure", |cx| cx.read(|cx| reading.read(cx).empty_text() == "Could not read the local cache."));
    cx.read(|cx| assert!(reading.read(cx).shown.detail.is_none()));
}

#[gpui_kit::test]
fn a_pull_request_without_details_shows_as_its_conversation(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "106");
    wait_for(cx, "issue detail", |cx| comment_count(cx, &reading).is_some());
    assert_eq!(detail_id(cx, &reading), Some(5));
    cx.read(|cx| assert!(!reading.read(cx).shown.missing));
}

#[gpui_kit::test]
fn a_row_without_a_cached_item_has_no_detail(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "105");
    cx.run_until_parked();
    cx.read(|cx| {
        let pane = reading.read(cx);
        assert!(pane.item.is_some());
        assert!(pane.target.is_none());
        assert!(pane.shown.detail.is_none());
    });
}

#[gpui_kit::test]
fn the_last_selection_wins_over_a_read_in_flight(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = panes(cx, handle, &ws);
    press_now(cx, handle, "j");
    press_now(cx, handle, "j");
    wait_for(cx, "detail of the second row", |cx| detail_id(cx, &reading) == Some(1));
    cx.run_until_parked();
    assert_eq!(detail_id(cx, &reading), Some(1));
}

#[gpui_kit::test]
fn another_item_returns_to_the_conversation_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "101");
    // Let the reload after the unread mark settle: a reload keeps the tab.
    wait_for(cx, "PR read after viewing", |cx| {
        cx.read(|cx| reading.read(cx).shown.detail.as_ref().is_some_and(|d| !d.row().unread))
    });
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Commits, cx));
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(reading.read(cx).shown.tab, PaneTab::Commits));
    select(cx, handle, &queue, "102");
    cx.read(|cx| assert_eq!(reading.read(cx).shown.tab, PaneTab::Conversation));
}

#[gpui_kit::test]
fn files_of_a_pull_request_without_a_clone_fail(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "101");
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Files, cx));
    wait_for(cx, "files failed", |cx| {
        cx.read(|cx| {
            let files = reading.read(cx).shown.files.clone();
            files.is_some_and(|f| matches!(f.read(cx).load, crate::views::Load::Failed(_)))
        })
    });
}

#[gpui_kit::test]
fn changed_issues_reload_the_pane(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "102");
    // Wait for the reload that follows the unread mark, so it cannot land after the insert.
    wait_for(cx, "issue read after viewing", |cx| {
        cx.read(|cx| reading.read(cx).shown.detail.as_ref().is_some_and(|d| !d.row().unread))
    });
    cx.update(|cx| crate::accounts::Accounts::active(cx).read(cx).db().write(|c| {
        c.execute("INSERT INTO comments(id,issue_id,author_id,body_md,created_at,updated_at) VALUES (3,1,2,'new',2,2)", [])
    }))
    .unwrap();
    cx.update(|cx| Store::emit_changed(&crate::accounts::Accounts::active(cx), Scope::ISSUES, cx));
    wait_for(cx, "second comment", |cx| comment_count(cx, &reading) == Some(2));
    cx.read(|cx| assert_eq!(reading.read(cx).shown.tab, PaneTab::Conversation));
}

// ---- action bar and keys (step 4) ------------------------------------------

fn kinds(cx: &mut TestAppContext) -> Vec<String> {
    actions(cx).into_iter().map(|(kind, _)| kind).collect()
}

fn notification<T: rusqlite::types::FromSql>(cx: &mut TestAppContext, id: &str, column: &str) -> T {
    let sql = format!("SELECT {column} FROM notifications WHERE id = ?1");
    read_db(cx, move |c| c.query_row(&sql, [id], |r| r.get(0)))
}

fn reply_open(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> bool {
    cx.read(|cx| reading.read(cx).shown.reply.is_some())
}

/// Select `key` and wait until its item is on show.
fn show(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>, key: &str, id: i64) -> (Entity<Queue>, Entity<ReadingPane>) {
    let (queue, reading) = panes(cx, handle, ws);
    select(cx, handle, &queue, key);
    wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(id));
    (queue, reading)
}

#[gpui_kit::test]
fn a_approves_the_pull_request(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "a");
    // A second `a` in the undo time does not approve twice.
    press_now(cx, handle, "a");
    cx.run_until_parked();
    assert!(payloads(cx, "submit_review").is_empty(), "waits for Undo");
    assert_eq!((count(cx, handle, "action-approve"), count(cx, handle, "action-approve-undo")), (0, 1));
    cx.executor().advance_clock(UNDO_DONE);
    wait_for(cx, "approve queued", |cx| !payloads(cx, "submit_review").is_empty());
    let reviews = payloads(cx, "submit_review");
    assert_eq!(reviews.len(), 1);
    assert!(reviews[0].contains("APPROVE"), "payload: {}", reviews[0]);
    assert_eq!((count(cx, handle, "action-approve"), count(cx, handle, "action-approve-undo")), (1, 0));
    // Applied at once: a local review row.
    let state: String = read_db(cx, |c| c.query_row("SELECT state FROM reviews WHERE pr_id = 3", [], |r| r.get(0)));
    assert_eq!(state, "APPROVED");
}

#[gpui_kit::test]
fn an_own_pull_request_has_no_approve(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    crate::test_support::write(
        cx,
        "INSERT INTO settings(key, value_json)
           SELECT 'viewer', json_object('id', u.id, 'login', u.login) FROM issues i JOIN users u ON u.id = i.author_id WHERE i.id = 3;",
        Scope::ISSUES,
    );
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    assert_eq!((count(cx, handle, "action-approve"), count(cx, handle, "action-merge")), (0, 1));
    press_now(cx, handle, "a");
    assert!(cx.read(|cx| reading.read(cx).approval.is_none() && reading.read(cx).shown.notice.is_some()));
    press_now(cx, handle, "r");
    assert_eq!((count(cx, handle, "review-approve"), count(cx, handle, "review-request-changes")), (0, 0));
    assert_eq!(count(cx, handle, "reply-send"), 1);
    press_now(cx, handle, "escape");
    // Nor has its row menu: Close is where an issue has it.
    right_click(cx, handle, 0);
    wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(3));
    pick_item(cx, handle, ISSUE_CLOSE);
    wait_for(cx, "close queued", |cx| !payloads(cx, "set_state").is_empty());
}

#[gpui_kit::test]
fn undo_takes_an_approve_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    show(cx, handle, &ws, "101", 3);
    let task = |cx: &mut TestAppContext, id: &'static str| label(cx, handle, (id, 0usize));
    press_now(cx, handle, "a");
    assert_eq!(task(cx, "tray-task").as_deref(), Some("Send approval, Sends in 6 s"));
    click_now(cx, handle, "action-approve-undo");
    assert_eq!(count(cx, handle, "action-approve"), 1);
    assert_eq!(task(cx, "tray-task"), None);
    // The tray can do it too.
    press_now(cx, handle, "a");
    press_now(cx, handle, "ctrl-j");
    click_now(cx, handle, ("task-undo", 0usize));
    assert_eq!((count(cx, handle, "action-approve"), task(cx, "task")), (1, None));
    press_now(cx, handle, "ctrl-j");
    cx.executor().advance_clock(UNDO_DONE);
    press_now(cx, handle, "j");
    assert!(payloads(cx, "submit_review").is_empty());
}

#[gpui_kit::test]
fn the_next_row_sends_a_waiting_approve_once_for_the_first_pr(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "a");
    press_now(cx, handle, "j");
    wait_for(cx, "approve queued", |cx| !payloads(cx, "submit_review").is_empty());
    cx.executor().advance_clock(UNDO_DONE);
    cx.run_until_parked();
    let reviews = payloads(cx, "submit_review");
    assert_eq!(reviews.len(), 1);
    assert!(reviews[0].contains("\"pr_id\":3"), "{reviews:?}");
}

#[gpui_kit::test]
fn leaving_a_pr_view_keeps_undo_window_and_quitting_sends_immediately(cx: &mut TestAppContext) {
    // Navigating away keeps the cached PR's undo timer running, then sends after UNDO_DONE.
    let (handle, _, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    press_now(cx, handle, "a");
    press_now(cx, handle, "escape");
    assert!(payloads(cx, "submit_review").is_empty(), "undo window stays alive while cached");
    cx.executor().advance_clock(UNDO_DONE);
    wait_for(cx, "approve queued after undo window", |cx| !payloads(cx, "submit_review").is_empty());
    assert_eq!(payloads(cx, "submit_review").len(), 1);

    // Quitting sends a waiting approve immediately before exit.
    let (handle2, _, _dir2) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    press_now(cx, handle2, "a");
    assert!(payloads(cx, "submit_review").is_empty());
    cx.update_window(handle2, |_, window, _| window.remove_window()).unwrap();
    cx.quit();
    assert_eq!(payloads(cx, "submit_review").len(), 1);
}

#[gpui_kit::test]
fn thread_diff_toggle_and_inline_checks_and_commits_strips(cx: &mut TestAppContext) {
    // PR 3 starts with a passing check and 1 commit: both closed.
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    assert_eq!(count(cx, handle, "reading-mode-toggle"), 1);
    assert_eq!(count(cx, handle, "pr-checks-strip"), 1);
    assert_eq!(count(cx, handle, "pr-commits-strip"), 1);
    assert_eq!(count(cx, handle, "pr-checks-list"), 0, "passing checks stay collapsed");
    assert_eq!(count(cx, handle, "pr-commits-list"), 0, "commits stay collapsed");

    // Clicking Commits expands its list; clicking again collapses it.
    click_now(cx, handle, "pr-commits-strip");
    assert_eq!(count(cx, handle, "pr-commits-list"), 1);
    click_now(cx, handle, "pr-commits-strip");
    assert_eq!(count(cx, handle, "pr-commits-list"), 0);

    // `d` toggles between Thread and Diff; clicking `Thread` returns.
    press_now(cx, handle, "d");
    assert_eq!(cx.read(|cx| reading.read(cx).shown.tab), PaneTab::Files);
    assert_eq!(count(cx, handle, "pr-checks-strip"), 0, "strips hide in Diff mode");
    click_now(cx, handle, "reading-mode-thread");
    assert_eq!(cx.read(|cx| reading.read(cx).shown.tab), PaneTab::Conversation);
    assert_eq!(count(cx, handle, "pr-checks-strip"), 1);

    // A failed check shows by name without a click.
    let dir2 = tempfile::tempdir().unwrap();
    let fail_sql = format!("{SEED} UPDATE checks SET conclusion = 'FAILURE' WHERE id = 1;");
    let (handle2, ws2) = open_seeded(cx, dir2.path(), &fail_sql);
    cx.run_until_parked();
    cx.update_window(handle2, |_, window, cx| {
        ws2.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: 3 }, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    let reading2 = active_pane(cx, handle2, &ws2);
    wait_for(cx, "failing PR detail", |cx| detail_id(cx, &reading2) == Some(3));
    cx.update_window(handle2, |_, window, cx| window.render_frame(cx)).unwrap();
    assert_eq!(count(cx, handle2, "pr-checks-list"), 0);
    assert_eq!(count_id(cx, handle2, ("failed-check", 0usize)), 1, "the closed row names the failed check");
    click_now(cx, handle2, "pr-checks-strip");
    assert_eq!(count(cx, handle2, "pr-checks-list"), 1);
}

#[gpui_kit::test]
fn standalone_pr_back_breadcrumb_and_escape_return(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = open_seeded(cx, dir.path(), SEED);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: 3 }, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "PR detail", |cx| detail_id(cx, &reading) == Some(3));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    assert_eq!(count(cx, handle, "reading-back"), 1);

    // Click breadcrumb returns to Inbox.
    click_now(cx, handle, "reading-back");
    assert_eq!(crate::test_support::tabs(cx, &ws), ["*Inbox", "#1 a pull request"]);

    // Open again and press Esc to return to Inbox.
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: 3 }, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    press_now(cx, handle, "escape");
    assert_eq!(crate::test_support::tabs(cx, &ws), ["*Inbox", "#1 a pull request"]);
}

#[gpui_kit::test]
fn a_merge_goes_out_after_a_waiting_approve(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "a");
    reading.update(cx, |pane, cx| {
        pane.pick_merge(MergeMethod::Squash, cx);
        pane.confirm_merge(cx);
    });
    wait_for(cx, "merge queued", |cx| kinds(cx).contains(&"merge".to_owned()));
    let sent: Vec<String> = kinds(cx).into_iter().filter(|k| k == "merge" || k == "submit_review").collect();
    assert_eq!(sent, ["submit_review", "merge"]);
}

/// Dependabot's release notes are HTML in the markdown. Paragraphs with
/// inline code once shared one element id, and all but one lost their text.
#[gpui_kit::test]
fn every_html_list_item_with_code_shows_its_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let body = "<details><summary>Release notes</summary><blockquote><ul>\
        <li>first adds <code>a</code> attribute</li>\
        <li>second adds <code>b</code> attribute</li>\
        <li>third adds <code>c</code> attribute</li></ul></blockquote></details>";
    let sql = format!("{SEED} UPDATE issues SET body_md = '{body}' WHERE id = 1;");
    let (handle, ws) = crate::test_support::start_on(cx, dir.path(), &sql, ViewRef::Issue { id: 1 });
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(1));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let painted: Vec<String> = gpui_kit::base::test_support::texts(window).iter().map(|t| t.text().to_string()).collect();
        for want in ["first adds", "second adds", "third adds"] {
            assert!(painted.iter().any(|t| t.contains(want)), "{want:?} was not painted: {painted:?}");
        }
    })
    .unwrap();
}

#[gpui_kit::test]
fn the_conversation_keeps_a_readable_width(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    for (window_width, want) in [(2000., Some(690.)), (800., None)] {
        cx.simulate_window_resize(handle, gpui_kit::size(gpui_kit::px(window_width), gpui_kit::px(700.)));
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let pane = window.find("conversation").bounds();
            let item = window.find_all("conversation-item")[0].bounds();
            assert_eq!(item.left() - pane.left(), gpui_kit::px(SHEET_PADDING), "left-aligned");
            match want {
                Some(want) => assert_eq!(item.size.width, gpui_kit::px(want)),
                None => assert_eq!(item.size.width, pane.size.width - gpui_kit::px(2. * SHEET_PADDING)),
            }
        })
        .unwrap();
    }
    drop(reading);
}

#[gpui_kit::test]
fn the_palette_opens_the_tabs_and_the_merge_confirm(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    let dispatch = |cx: &mut TestAppContext, action: Box<dyn gpui_kit::Action>| {
        cx.update_window(handle, |_, window, cx| window.dispatch_action(action, cx)).unwrap();
        cx.run_until_parked();
    };
    let tab = |cx: &mut TestAppContext| cx.read(|cx| reading.read(cx).shown.tab);
    dispatch(cx, Box::new(ShowCommits));
    assert_eq!(tab(cx), PaneTab::Commits);
    dispatch(cx, Box::new(ShowChecks));
    assert_eq!(tab(cx), PaneTab::Checks);
    dispatch(cx, Box::new(ShowConversation));
    assert_eq!(tab(cx), PaneTab::Conversation);
    dispatch(cx, Box::new(StartMerge));
    assert_eq!(cx.read(|cx| reading.read(cx).shown.merge_confirm), Some(MergeMethod::Merge));
    assert!(!kinds(cx).contains(&"merge".to_owned()));
}

#[gpui_kit::test]
fn a_on_an_issue_queues_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    show(cx, handle, &ws, "102", 1);
    press_now(cx, handle, "a");
    cx.run_until_parked();
    assert!(!kinds(cx).contains(&"submit_review".to_owned()), "{:?}", kinds(cx));
}

#[gpui_kit::test]
fn r_opens_a_reply_and_ctrl_enter_sends_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "r");
    assert!(reply_open(cx, &reading));
    // The action keys type text in the box; they do not act.
    cx.update_window(handle, |_, window, cx| window.input("lgtm, ahead", cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    assert!(!reply_open(cx, &reading));
    wait_for(cx, "comment queued", |cx| kinds(cx).contains(&"comment".to_owned()));
    let kinds = kinds(cx);
    assert!(!kinds.contains(&"submit_review".to_owned()), "{kinds:?}");
    let comment = actions(cx).into_iter().find(|(kind, _)| kind == "comment").unwrap().1;
    assert!(comment.contains("lgtm, ahead"), "payload: {comment}");
    // Focus is back on the queue: `j` moves the selection again.
    press_now(cx, handle, "j");
    cx.read(|cx| assert_eq!(queue.read(cx).selected_key(), Some("102")));
}

#[gpui_kit::test]
fn escape_closes_the_reply_without_sending(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "102", 1);
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| window.input("draft", cx)).unwrap();
    press_now(cx, handle, "escape");
    cx.run_until_parked();
    assert!(!reply_open(cx, &reading));
    assert!(!kinds(cx).contains(&"comment".to_owned()), "{:?}", kinds(cx));
}

// ---- a cancelled change (T3, T4 of the sync plan) --------------------------

fn reply_text(cx: &mut TestAppContext, handle: AnyWindowHandle, reading: &Entity<ReadingPane>) -> Option<String> {
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    cx.read(|cx| reading.read(cx).shown.reply.as_ref().map(|reply| reply.read(cx).value().to_string()))
}

/// Comment `text` on the item on show; it waits, because the app is offline.
fn comment(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| window.input(text, cx)).unwrap();
    press_now(cx, handle, "ctrl-enter");
    wait_for(cx, "comment queued", |cx| payloads(cx, "comment").iter().any(|p| p.contains(text)));
}

#[gpui_kit::test]
fn the_text_of_a_cancelled_comment_goes_back_into_the_field(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "102", 1);
    comment(cx, handle, "hello");
    wait_for(cx, "the comment on the page", |cx| comment_count(cx, &reading) == Some(2));
    cancel_change(cx, handle);
    assert_eq!(reply_text(cx, handle, &reading).as_deref(), Some("hello"));
    wait_for(cx, "the comment is off the page", |cx| comment_count(cx, &reading) == Some(1));
    // Sent again, it is a comment like any other.
    press_now(cx, handle, "r");
    press_now(cx, handle, "ctrl-enter");
    wait_for(cx, "comment queued", |cx| !payloads(cx, "comment").is_empty());
    assert_eq!(reply_text(cx, handle, &reading), None);
}

/// Another item is on show: the field opens with the text when the item is
/// opened, each time, until the user changes or closes it.
#[gpui_kit::test]
fn the_text_of_a_cancelled_comment_waits_for_its_item(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = show(cx, handle, &ws, "101", 3);
    comment(cx, handle, "hello");
    let go = |cx: &mut TestAppContext, key: &str, row: &str, id| {
        press_now(cx, handle, key);
        assert_eq!(cx.read(|cx| queue.read(cx).selected_key().map(str::to_owned)).as_deref(), Some(row));
        wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(id));
    };
    go(cx, "j", "102", 1);
    cancel_change(cx, handle);
    assert_eq!(reply_text(cx, handle, &reading), None, "it is the text of the other one");
    for _ in 0..2 {
        go(cx, "k", "101", 3);
        assert_eq!(reply_text(cx, handle, &reading).as_deref(), Some("hello"));
        go(cx, "j", "102", 1);
        assert_eq!(reply_text(cx, handle, &reading), None);
    }
    go(cx, "k", "101", 3);
    assert_eq!(reply_text(cx, handle, &reading).as_deref(), Some("hello"));
    press_now(cx, handle, "r");
    press_now(cx, handle, "escape");
    assert_eq!(reply_text(cx, handle, &reading), None);
    go(cx, "j", "102", 1);
    go(cx, "k", "101", 3);
    assert_eq!(reply_text(cx, handle, &reading), None, "the user closed it");
}

#[gpui_kit::test]
fn the_text_of_a_cancelled_comment_does_not_replace_a_newer_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "102", 1);
    comment(cx, handle, "hello");
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| window.input("newer", cx)).unwrap();
    cancel_change(cx, handle);
    assert_eq!(reply_text(cx, handle, &reading).as_deref(), Some("newer"));
    // It is dropped, also when the field is empty later.
    cx.update_window(handle, |_, window, cx| {
        window.press("ctrl-a", cx);
        window.press("backspace", cx);
    })
    .unwrap();
    assert_eq!(reply_text(cx, handle, &reading).as_deref(), Some(""));
}

// ---- a text that is not sent yet (#66) --------------------------------------

fn write_reply(cx: &mut TestAppContext, handle: AnyWindowHandle, text: &str) {
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| window.input(text, cx)).unwrap();
}

/// Another item comes on show before the text is sent.
#[gpui_kit::test]
fn a_written_reply_waits_for_its_item(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    // To issue 1, and back to PR 3.
    let away_and_back = |cx: &mut TestAppContext| {
        for (row, id) in [(1usize, 1), (0, 3)] {
            assert_eq!(detail_id(cx, &reading), Some(4 - id));
            click_now(cx, handle, ("queue-row", row));
            wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(id));
            if id == 1 {
                assert_eq!(reply_text(cx, handle, &reading), None, "it is the text of the other one");
            }
        }
        reply_text(cx, handle, &reading)
    };
    write_reply(cx, handle, "hello");
    assert_eq!(away_and_back(cx).as_deref(), Some("hello"));
    // The user goes on at its end.
    write_reply(cx, handle, " world");
    assert_eq!(away_and_back(cx).as_deref(), Some("hello world"));
    press_now(cx, handle, "r");
    press_now(cx, handle, "ctrl-a");
    press_now(cx, handle, "backspace");
    assert_eq!(away_and_back(cx), None, "the user removed it");
}

/// The item is on show beside the Inbox and in its own view: a text written
/// or sent in one is so in the other.
#[gpui_kit::test]
fn two_views_of_an_item_have_one_reply(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, beside) = show(cx, handle, &ws, "101", 3);
    let back = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.go_back(window, cx))).unwrap();
        reply_text(cx, handle, &beside)
    };
    write_reply(cx, handle, "hello");
    let own = open_pr_in(cx, handle, &ws, 3);
    assert_eq!(reply_text(cx, handle, &own).as_deref(), Some("hello"));
    write_reply(cx, handle, " world");
    assert_eq!(back(cx).as_deref(), Some("hello world"));
    open_pr_in(cx, handle, &ws, 3);
    press_now(cx, handle, "r");
    press_now(cx, handle, "ctrl-enter");
    wait_for(cx, "comment queued", |cx| payloads(cx, "comment").iter().any(|p| p.contains("hello world")));
    assert_eq!(back(cx), None, "it is sent");
}

#[gpui_kit::test]
fn quit_with_a_written_reply_asks_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    show(cx, handle, &ws, "102", 1);
    write_reply(cx, handle, "hello");
    let mut window = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(!window.simulate_close());
    window.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    // The user drops it.
    press_now(cx, handle, "escape");
    assert!(window.simulate_close());
}

/// `E` hides the row at once, also before GitHub has it.
#[gpui_kit::test]
fn a_cancelled_done_shows_the_row_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, _) = show(cx, handle, &ws, "102", 1);
    press_now(cx, handle, "e");
    let has_row = |cx: &mut TestAppContext| cx.read(|cx| queue.read(cx).keys().contains(&"102"));
    wait_for(cx, "done queued", |cx| kinds(cx).contains(&"notification_done".to_owned()));
    wait_for(cx, "row gone", |cx| !has_row(cx));
    cancel_change(cx, handle);
    wait_for(cx, "the row is back", has_row);
}

#[gpui_kit::test]
fn e_marks_the_row_done_and_selects_the_next(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = show(cx, handle, &ws, "102", 1);
    press_now(cx, handle, "e");
    wait_for(cx, "row gone", |cx| cx.read(|cx| !queue.read(cx).keys().contains(&"102")));
    assert!(notification::<Option<i64>>(cx, "102", "done_at").is_some());
    // Done goes to GitHub too, for this thread.
    wait_for(cx, "done queued", |cx| kinds(cx).contains(&"notification_done".to_owned()));
    let done = actions(cx).into_iter().find(|(kind, _)| kind == "notification_done").unwrap().1;
    assert!(done.contains("\"102\""), "payload: {done}");
    // `103` took its place.
    cx.read(|cx| {
        assert_eq!(queue.read(cx).selected_key(), Some("103"));
        assert_eq!(reading.read(cx).item.as_ref().map(|r| r.key.as_str()), Some("103"));
    });
}

#[gpui_kit::test]
fn h_snoozes_the_row_for_a_day(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, _) = show(cx, handle, &ws, "102", 1);
    press_now(cx, handle, "h");
    wait_for(cx, "row gone", |cx| cx.read(|cx| !queue.read(cx).keys().contains(&"102")));
    let until: i64 = notification::<Option<i64>>(cx, "102", "snoozed_until").unwrap();
    let left = until - fl_sync::now();
    assert!((86_000..=86_400).contains(&left), "snoozed for {left} s");
}

#[gpui_kit::test]
fn done_and_snooze_need_an_inbox_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Issue { id: 1 }, window, cx));
    })
    .unwrap();
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "issue detail", |cx| detail_id(cx, &reading) == Some(1));
    press_now(cx, handle, "e");
    press_now(cx, handle, "h");
    cx.run_until_parked();
    let marked: i64 = read_db(cx, |c| {
        c.query_row("SELECT COUNT(*) FROM notifications WHERE done_at IS NOT NULL OR snoozed_until IS NOT NULL", [], |r| r.get(0))
    });
    assert_eq!(marked, 0);
}

/// Open `view` in a tab and wait for its detail.
fn open_item(cx: &mut TestAppContext, view: ViewRef, id: i64) -> (AnyWindowHandle, Entity<ReadingPane>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(view, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(id));
    (handle, reading, dir)
}

fn issue_state(cx: &mut TestAppContext, id: i64) -> String {
    read_db(cx, |c| c.query_row("SELECT state FROM issues WHERE id = ?1", [id], |r| r.get(0)))
}

fn shown_state(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> Option<IssueState> {
    cx.read(|cx| reading.read(cx).shown.detail.as_ref().map(|d| d.row().state))
}

#[gpui_kit::test]
fn x_closes_then_reopens_the_item(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Issue { id: 1 }, 1);
    press_now(cx, handle, "x");
    // Applied at once; the pane reloads on `issues` and offers Reopen.
    wait_for(cx, "closed", |cx| shown_state(cx, &reading) == Some(IssueState::Closed));
    assert_eq!(issue_state(cx, 1), "closed");
    pick_more(cx, handle, MORE_STATE);
    wait_for(cx, "open", |cx| shown_state(cx, &reading) == Some(IssueState::Open));
    press_now(cx, handle, "x");
    wait_for(cx, "closed again", |cx| shown_state(cx, &reading) == Some(IssueState::Closed));
    press_now(cx, handle, "x");
    wait_for(cx, "open again", |cx| shown_state(cx, &reading) == Some(IssueState::Open));
    assert_eq!(issue_state(cx, 1), "open");
    let states: Vec<String> =
        actions(cx).into_iter().filter(|(kind, _)| kind == "set_state").map(|(_, payload)| payload).collect();
    // The reopen supersedes the close that was never sent.
    assert!(states.last().is_some_and(|p| p.contains("open")), "{states:?}");
}

#[gpui_kit::test]
fn merge_waits_for_the_confirm(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    cx.read(|cx| assert_eq!(reading.read(cx).merge_state(), merge::MergeState::Ready));
    reading.update(cx, |pane, cx| pane.pick_merge(fl_types::MergeMethod::Squash, cx));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    assert!(!kinds(cx).contains(&"merge".to_owned()), "picking a method sends nothing");
    cx.update_window(handle, |_, window, cx| {
        window.click("action-merge-confirm", cx);
        window.render_frame(cx);
    })
    .unwrap();
    wait_for(cx, "merge queued", |cx| kinds(cx).contains(&"merge".to_owned()));
    let merge = actions(cx).into_iter().find(|(kind, _)| kind == "merge").unwrap().1;
    assert!(merge.contains("squash"), "payload: {merge}");
    assert_eq!(issue_state(cx, 3), "merged");
    // A merged PR has no Merge, Close or Approve.
    wait_for(cx, "merged", |cx| shown_state(cx, &reading) == Some(IssueState::Merged));
    cx.read(|cx| assert_eq!(reading.read(cx).merge_state(), merge::MergeState::None));
}

#[gpui_kit::test]
fn merge_cancel_and_other_items_drop_the_pick(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    reading.update(cx, |pane, cx| pane.pick_merge(fl_types::MergeMethod::Rebase, cx));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("action-merge-cancel", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.read(|cx| assert!(reading.read(cx).shown.merge_confirm.is_none()));
    assert!(!kinds(cx).contains(&"merge".to_owned()));
}

#[gpui_kit::test]
fn merge_is_blocked_for_a_draft_or_a_conflict(cx: &mut TestAppContext) {
    let (_, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    crate::test_support::write(cx, "UPDATE pr_details SET is_draft = 1 WHERE issue_id = 3", Scope::ISSUES);
    wait_for(cx, "draft", |cx| {
        cx.read(|cx| reading.read(cx).merge_state() == merge::MergeState::Blocked("Draft"))
    });
    crate::test_support::write(
        cx,
        "UPDATE pr_details SET is_draft = 0, mergeable = 'CONFLICTING' WHERE issue_id = 3",
        Scope::ISSUES,
    );
    wait_for(cx, "conflict", |cx| {
        cx.read(|cx| reading.read(cx).merge_state() == merge::MergeState::Blocked("Has conflicts"))
    });
    // Confirm re-checks: a pick made before the block sends nothing.
    reading.update(cx, |pane, cx| {
        pane.pick_merge(fl_types::MergeMethod::Merge, cx);
        pane.confirm_merge(cx);
    });
    cx.run_until_parked();
    assert!(!kinds(cx).contains(&"merge".to_owned()));
}

// ---- review composer (parity step 2) ---------------------------------------

fn count(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> usize {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.find_all(id).len()
    })
    .unwrap()
}

#[gpui_kit::test]
fn request_changes_sends_the_body_as_a_review(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| window.input("please split this", cx)).unwrap();
    click_now(cx, handle, "review-request-changes");
    assert!(!reply_open(cx, &reading));
    wait_for(cx, "review queued", |cx| kinds(cx).contains(&"submit_review".to_owned()));
    let review = actions(cx).into_iter().find(|(kind, _)| kind == "submit_review").unwrap().1;
    assert!(review.contains("REQUEST_CHANGES") && review.contains("please split this"), "payload: {review}");
    assert!(!kinds(cx).contains(&"comment".to_owned()));
    let state: String = read_db(cx, |c| c.query_row("SELECT state FROM reviews WHERE pr_id = 3", [], |r| r.get(0)));
    assert_eq!(state, "CHANGES_REQUESTED");
}

#[gpui_kit::test]
fn approve_from_the_composer_keeps_the_body(cx: &mut TestAppContext) {
    let (handle, _, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| window.input("nice work", cx)).unwrap();
    click_now(cx, handle, "review-approve");
    wait_for(cx, "review queued", |cx| kinds(cx).contains(&"submit_review".to_owned()));
    let review = actions(cx).into_iter().find(|(kind, _)| kind == "submit_review").unwrap().1;
    assert!(review.contains("APPROVE") && review.contains("nice work"), "payload: {review}");
}

#[gpui_kit::test]
fn request_changes_needs_a_body(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    press_now(cx, handle, "r");
    cx.update_window(handle, |_, window, cx| {
        reading.update(cx, |pane, cx| pane.send_review(ReviewEvent::RequestChanges, window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert!(reply_open(cx, &reading), "an empty request keeps the box open");
    assert!(!kinds(cx).contains(&"submit_review".to_owned()), "{:?}", kinds(cx));
}

#[gpui_kit::test]
fn an_issue_reply_has_no_review_buttons(cx: &mut TestAppContext) {
    let (handle, _, _dir) = open_item(cx, ViewRef::Issue { id: 1 }, 1);
    press_now(cx, handle, "r");
    assert_eq!(count(cx, handle, "reply-send"), 1);
    assert_eq!(count(cx, handle, "review-approve"), 0);
    assert_eq!(count(cx, handle, "review-request-changes"), 0);
}

// ---- links to GitHub (plan 011 step 1) --------------------------------------

fn copied(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui_kit::test]
fn o_opens_the_item_on_github_and_copy_link_copies_its_url(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, _) = show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "o");
    assert_eq!(cx.opened_url().as_deref(), Some("https://github.com/o/b/pull/1"));
    cx.update_window(handle, |_, window, cx| window.dispatch_action(Box::new(CopyLink), cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(copied(cx).as_deref(), Some("https://github.com/o/b/pull/1"));
    // An issue, then a release: a row without an item links to its repo.
    select(cx, handle, &queue, "102");
    press_now(cx, handle, "o");
    assert_eq!(cx.opened_url().as_deref(), Some("https://github.com/o/a/issues/1"));
    select(cx, handle, &queue, "105");
    press_now(cx, handle, "o");
    assert_eq!(cx.opened_url().as_deref(), Some("https://github.com/o/b"));
}

#[gpui_kit::test]
fn the_header_copies_the_branch_and_a_check_row_opens_its_page(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    click_now(cx, handle, "head-branch");
    assert_eq!(copied(cx).as_deref(), Some("topic"));
    click_now(cx, handle, "open-on-github");
    assert_eq!(cx.opened_url().as_deref(), Some("https://github.com/o/b/pull/1"));

    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Checks, cx));
    assert_eq!(count_check_rows(cx, handle), 0, "a check without a URL is no link");
    crate::test_support::write(cx, "UPDATE checks SET url = 'https://ci.example/run/1' WHERE id = 1", Scope::PR);
    wait_for(cx, "check URL", |cx| count_check_rows(cx, handle) == 1);
    cx.update_window(handle, |_, window, cx| window.click(("check", 0usize), cx)).unwrap();
    assert_eq!(cx.opened_url().as_deref(), Some("https://ci.example/run/1"));
}

fn count_check_rows(cx: &mut TestAppContext, handle: AnyWindowHandle) -> usize {
    count_id(cx, handle, ("check", 0usize))
}

fn count_id(cx: &mut TestAppContext, handle: AnyWindowHandle, id: (&'static str, usize)) -> usize {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.find_all(id).len()
    })
    .unwrap()
}

// ---- right-click menu (plan 011 step 2) --------------------------------------

fn right_click(cx: &mut TestAppContext, handle: AnyWindowHandle, row: usize) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.right_click(("queue-row", row), cx);
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
}

/// Pick the open menu's item `ix` (separators count).
fn pick_item(cx: &mut TestAppContext, handle: AnyWindowHandle, ix: usize) {
    cx.update_window(handle, |_, window, cx| window.within("popup-menu").click(ix, cx)).unwrap();
}

/// The header's "..." menu: Labels | Assignees | --- | Close or Reopen.
const MORE_ASSIGNEES: usize = 1;
const MORE_STATE: usize = 3;

fn pick_more(cx: &mut TestAppContext, handle: AnyWindowHandle, ix: usize) {
    click_now(cx, handle, "reading-more");
    pick_item(cx, handle, ix);
}

/// Open | GitHub | link | --- | Reply | Labels | Assignees | Close | --- | Done | Snooze.
const ISSUE_CLOSE: usize = 7;
/// The same with Approve before Reply.
const PR_CLOSE: usize = 8;

#[gpui_kit::test]
fn the_row_menu_acts_on_the_clicked_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = show(cx, handle, &ws, "101", 3);
    right_click(cx, handle, 1);
    cx.read(|cx| assert_eq!(queue.read(cx).selected_key(), Some("102")));
    wait_for(cx, "issue detail", |cx| detail_id(cx, &reading) == Some(1));
    pick_item(cx, handle, ISSUE_CLOSE);
    wait_for(cx, "close queued", |cx| !payloads(cx, "set_state").is_empty());
    let sent = payloads(cx, "set_state");
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("\"issue_id\":1") && sent[0].contains("closed"), "{sent:?}");
    assert_eq!(issue_state(cx, 3), "open");
    // Focus is back on the queue.
    press_now(cx, handle, "j");
    cx.read(|cx| assert_eq!(queue.read(cx).selected_key(), Some("103")));
}

/// The details of the clicked row load after the selection: a pick before
/// they arrive must not run on the item that was on show.
#[gpui_kit::test]
fn a_menu_pick_before_the_details_never_hits_the_old_item(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    right_click(cx, handle, 1);
    assert_eq!(detail_id(cx, &reading), None, "not loaded yet");
    pick_item(cx, handle, ISSUE_CLOSE);
    wait_for(cx, "issue detail", |cx| detail_id(cx, &reading) == Some(1));
    assert_eq!(issue_state(cx, 3), "open");
    assert!(payloads(cx, "set_state").iter().all(|p| p.contains("\"issue_id\":1")), "{:?}", payloads(cx, "set_state"));
}

#[gpui_kit::test]
fn a_row_that_leaves_under_its_menu_takes_the_action_with_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = panes(cx, handle, &ws);
    right_click(cx, handle, 0);
    wait_for(cx, "PR detail", |cx| is_pr_detail(cx, &reading));
    crate::test_support::write(cx, "DELETE FROM notifications WHERE id = '101'", Scope::INBOX);
    wait_for(cx, "neighbour on show", |cx| detail_id(cx, &reading) == Some(1));
    cx.read(|cx| assert_eq!(queue.read(cx).selected_key(), Some("102")));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    pick_item(cx, handle, PR_CLOSE);
    cx.run_until_parked();
    assert!(payloads(cx, "set_state").is_empty(), "{:?}", payloads(cx, "set_state"));
}

// ---- labels and assignees (parity step 3) ----------------------------------

const LABELS: &str = "INSERT INTO labels(id, repo_id, name, color) VALUES (1, 1, 'bug', 'd73a4a'), (2, 1, 'docs', '0075ca'),
    (3, 2, 'other repo', 'ffffff');";

fn picker_kind(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> Option<pickers::PickerKind> {
    cx.read(|cx| reading.read(cx).shown.picker.as_ref().map(|p| p.kind))
}

fn choices_loaded(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> bool {
    cx.read(|cx| reading.read(cx).shown.picker.as_ref().is_some_and(|p| p.choices.is_some()))
}

fn payloads(cx: &mut TestAppContext, kind: &str) -> Vec<String> {
    actions(cx).into_iter().filter(|(k, _)| k == kind).map(|(_, p)| p).collect()
}

fn click_pick(cx: &mut TestAppContext, handle: AnyWindowHandle, id: usize) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(("pick", id), cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
fn l_opens_the_labels_of_the_repo_and_a_click_sends_the_set(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Issue { id: 1 }, 1);
    crate::test_support::write(cx, LABELS, Scope::default());
    press_now(cx, handle, "l");
    assert_eq!(picker_kind(cx, &reading), Some(pickers::PickerKind::Labels));
    wait_for(cx, "choices", |cx| choices_loaded(cx, &reading));
    // The labels of this repo only.
    let ids: Vec<i64> = cx.read(|cx| reading.read(cx).visible_choices(cx).iter().map(|c| c.id).collect());
    assert_eq!(ids, [1, 2]);

    click_pick(cx, handle, 1);
    wait_for(cx, "labels queued", |cx| !payloads(cx, "set_labels").is_empty());
    // Applied at once; the header marks the field pending.
    wait_for(cx, "pending", |cx| cx.read(|cx| reading.read(cx).field_pending(pickers::PickerKind::Labels)));
    assert_eq!(count(cx, handle, "labels-pending"), 1);
    let on: i64 = crate::test_support::query_i64(cx, "SELECT COUNT(*) FROM issue_labels WHERE issue_id = 1 AND label_id = 1");
    assert_eq!(on, 1);

    // A second click sends the whole set and supersedes the first.
    click_pick(cx, handle, 2);
    wait_for(cx, "second set", |cx| payloads(cx, "set_labels").last().is_some_and(|p| p.contains("[1,2]")));
    let pending: i64 = crate::test_support::query_i64(
        cx,
        "SELECT COUNT(*) FROM pending_fields WHERE table_name = 'issues' AND row_id = 1 AND field = 'labels'",
    );
    assert_eq!(pending, 1);
}

#[gpui_kit::test]
fn the_assignee_search_and_enter_pick_the_first_match(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Issue { id: 1 }, 1);
    pick_more(cx, handle, MORE_ASSIGNEES);
    assert_eq!(picker_kind(cx, &reading), Some(pickers::PickerKind::Assignees));
    wait_for(cx, "choices", |cx| choices_loaded(cx, &reading));
    // Keys type into the search box; `l` does not act.
    cx.update_window(handle, |_, window, cx| window.input("BO", cx)).unwrap();
    let ids: Vec<i64> = cx.read(|cx| reading.read(cx).visible_choices(cx).iter().map(|c| c.id).collect());
    assert_eq!(ids, [2]);
    press_now(cx, handle, "enter");
    wait_for(cx, "assignees queued", |cx| !payloads(cx, "set_assignees").is_empty());
    assert!(payloads(cx, "set_assignees")[0].contains("[2]"), "{:?}", payloads(cx, "set_assignees"));
    wait_for(cx, "assigned", |cx| cx.read(|cx| reading.read(cx).shown.assignees.iter().any(|u| u.login == "bob")));
}

#[gpui_kit::test]
fn escape_after_a_picker_from_the_menu_gives_the_keys_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = show(cx, handle, &ws, "101", 3);
    pick_more(cx, handle, MORE_ASSIGNEES);
    assert!(picker_kind(cx, &reading).is_some());
    press_now(cx, handle, "escape");
    assert!(picker_kind(cx, &reading).is_none());
    press_now(cx, handle, "j");
    cx.read(|cx| assert_eq!(queue.read(cx).selected_key(), Some("102")));
}

#[gpui_kit::test]
fn the_reply_bar_keeps_its_buttons_inside_a_narrow_pane(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    let inside = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let bar = window.find("reply-bar").bounds();
            let ids = ["action-reply", "action-merge", "action-merge-confirm", "action-merge-cancel", "action-approve"];
            let shown: Vec<_> = ids.iter().flat_map(|id| window.find_all(*id)).map(|e| e.bounds()).collect();
            for (ix, button) in shown.iter().enumerate() {
                assert!(button.left() >= bar.left() && button.right() <= bar.right(), "{button:?} in {bar:?}");
                assert!(shown[..ix].iter().all(|other| !other.intersects(button)), "{shown:?}");
            }
        })
        .unwrap();
    };
    cx.simulate_window_resize(handle, gpui_kit::size(gpui_kit::px(680.), gpui_kit::px(700.)));
    cx.run_until_parked();
    inside(cx);
    reading.update(cx, |pane, cx| pane.pick_merge(MergeMethod::Squash, cx));
    inside(cx);
}

#[gpui_kit::test]
fn a_reply_shows_only_the_action_that_waits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "r");
    assert_eq!(count(cx, handle, "action-approve") + count(cx, handle, "action-merge"), 0);
    reading.update(cx, |pane, cx| pane.pick_merge(MergeMethod::Squash, cx));
    assert_eq!(count(cx, handle, "action-merge-confirm"), 1);
    assert_eq!(count(cx, handle, "action-approve"), 0);
}

#[gpui_kit::test]
fn escape_closes_the_picker_and_another_item_drops_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    let (queue, reading) = show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "l");
    assert!(picker_kind(cx, &reading).is_some());
    press_now(cx, handle, "escape");
    assert!(picker_kind(cx, &reading).is_none());
    // Focus is back on the queue.
    press_now(cx, handle, "j");
    cx.read(|cx| assert_eq!(queue.read(cx).selected_key(), Some("102")));
    wait_for(cx, "issue", |cx| detail_id(cx, &reading) == Some(1));
    press_now(cx, handle, "l");
    assert!(picker_kind(cx, &reading).is_some());
    reading.update(cx, |pane, cx| pane.set_item(None, cx));
    assert!(picker_kind(cx, &reading).is_none());
    assert!(payloads(cx, "set_labels").is_empty());
}

// ---- merge method per repo, check state (parity G1 part 3) -----------------

pub(crate) fn open_pr_in(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>, id: i64) -> Entity<ReadingPane> {
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id }, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    let reading = active_pane(cx, handle, ws);
    wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(id) && is_pr_detail(cx, &reading));
    reading
}

fn saved_method(cx: &mut TestAppContext, repo_id: i64) -> Option<String> {
    read_db(cx, move |c| {
        use rusqlite::OptionalExtension as _;
        c.query_row("SELECT method FROM repo_merge_methods WHERE repo_id = ?1", [repo_id], |r| r.get(0)).optional()
    })
}

#[gpui_kit::test]
fn the_merge_button_offers_the_method_last_sent_in_the_repo(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    crate::test_support::write(
        cx,
        "INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at) VALUES
           (7,'I',2,3,1,'open','second PR',2,0,40), (8,'I',1,2,1,'open','other repo',2,0,40);
         INSERT INTO pr_details(issue_id,base_ref,head_ref,base_oid,head_oid,changed_files)
           VALUES (7,'main','t2','b1','h7',1), (8,'main','t3','b1','h8',1);",
        Scope::ISSUES,
    );
    // First merge in the repo: a merge commit.
    let reading = open_pr_in(cx, handle, &ws, 3);
    cx.read(|cx| assert_eq!(reading.read(cx).shown.merge_method, fl_types::MergeMethod::Merge));
    click_now(cx, handle, "action-merge");
    cx.read(|cx| assert_eq!(reading.read(cx).shown.merge_confirm, Some(fl_types::MergeMethod::Merge)));
    click_now(cx, handle, "action-merge-cancel");
    // Another method from the menu; saved when sent, before GitHub answers.
    reading.update(cx, |pane, cx| pane.pick_merge(fl_types::MergeMethod::Squash, cx));
    click_now(cx, handle, "action-merge-confirm");
    wait_for(cx, "method saved", |cx| saved_method(cx, 2).as_deref() == Some("squash"));
    wait_for(cx, "merge queued", |cx| actions(cx).into_iter().any(|(k, p)| k == "merge" && p.contains("squash")));

    // The next PR in that repo offers squash; a PR in another repo does not.
    let next = open_pr_in(cx, handle, &ws, 7);
    cx.read(|cx| assert_eq!(next.read(cx).shown.merge_method, fl_types::MergeMethod::Squash));
    click_now(cx, handle, "action-merge");
    cx.read(|cx| assert_eq!(next.read(cx).shown.merge_confirm, Some(fl_types::MergeMethod::Squash)));
    let other = open_pr_in(cx, handle, &ws, 8);
    cx.read(|cx| assert_eq!(other.read(cx).shown.merge_method, fl_types::MergeMethod::Merge));

    // A method that cannot be saved says so; the merge goes out.
    let trigger = "CREATE TRIGGER t BEFORE INSERT ON repo_merge_methods BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    crate::test_support::write(cx, trigger, Scope::REPOS);
    other.update(cx, |pane, cx| pane.pick_merge(fl_types::MergeMethod::Rebase, cx));
    click_now(cx, handle, "action-merge-confirm");
    wait_for(cx, "the notice", |cx| {
        let notice = cx.read(|cx| ws.read(cx).sync_watch().read(cx).notice().cloned());
        notice.is_some_and(|n| n.starts_with("Cannot save the merge method: "))
    });
    wait_for(cx, "merge queued", |cx| actions(cx).into_iter().any(|(k, p)| k == "merge" && p.contains("rebase")));
}

#[gpui_kit::test]
fn the_check_state_shows_beside_merge(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    assert_eq!(count(cx, handle, "merge-checks"), 0, "no combined state yet");
    crate::test_support::write(cx, "UPDATE pr_details SET check_state = 'FAILURE' WHERE issue_id = 3", Scope::ISSUES);
    wait_for(cx, "checks", |cx| cx.read(|cx| reading.read(cx).check_state() == Some(CheckState::Failure)));
    assert_eq!(count(cx, handle, "merge-checks"), 1);
    // Also beside a blocked Merge.
    crate::test_support::write(cx, "UPDATE pr_details SET is_draft = 1 WHERE issue_id = 3", Scope::ISSUES);
    wait_for(cx, "draft", |cx| {
        cx.read(|cx| reading.read(cx).merge_state() == merge::MergeState::Blocked("Draft"))
    });
    assert_eq!(count(cx, handle, "merge-checks"), 1);
}

/// A wheel notch over the Conversation scrolls over a few frames, not in one
/// jump, and ends where the jump would have.
#[gpui_kit::test]
fn a_wheel_notch_scrolls_the_conversation_smoothly(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, point};
    use std::time::{Duration, Instant};

    let dir = tempfile::tempdir().unwrap();
    let comments: String = (10..40)
        .map(|id| {
            format!(
                "INSERT INTO comments(id,issue_id,author_id,body_md,created_at,updated_at) \
                 VALUES ({id},3,2,'one\n\ntwo\n\nthree',{id},{id});"
            )
        })
        .collect();
    let (handle, ws) = open_seeded(cx, dir.path(), &format!("{SEED}{comments}"));
    cx.run_until_parked();
    let (_, reading) = show(cx, handle, &ws, "101", 3);
    let frame = |cx: &mut TestAppContext| cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    let top = |cx: &mut TestAppContext| cx.read(|cx| reading.read(cx).shown.conversation.scroll_top());
    frame(cx);
    assert_eq!(top(cx), 0.);

    // One notch: three lines of 20 px.
    cx.update_window(handle, |_, window, cx| window.scroll("conversation", ScrollDelta::Lines(point(0., -3.)), cx))
        .unwrap();
    let first = top(cx);
    assert!(first < 59., "the notch landed in one frame: {first}");
    let start = Instant::now();
    while top(cx) < 59.5 && start.elapsed() < Duration::from_secs(2) {
        frame(cx);
    }
    assert!((top(cx) - 60.).abs() < 0.5, "ended at {}", top(cx));
}

// ---- new since the last view (G4 step 3) -------------------------------------

#[gpui_kit::test]
fn an_item_opens_at_the_new_since_divider_until_it_is_reopened(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    // PR 3 was last opened at 5: bob's comment at 10 and commit at 20 are
    // new; my comments at 1 and 2 are old, enough to need a scroll.
    crate::test_support::write(
        cx,
        "INSERT INTO settings(key, value_json) VALUES ('viewer', '{\"login\":\"me\"}');
         UPDATE issues SET last_viewed_at = 5 WHERE id = 3;
         INSERT INTO comments(id,issue_id,author_id,body_md,created_at,updated_at) VALUES (3,3,2,'new from bob',10,10);
         INSERT INTO commits(repo_id,oid,headline,author_login,authored_at) VALUES (2,'h2','another','bob',20);
         INSERT INTO pr_commits(pr_id,oid,position) VALUES (3,'h2',1);
         WITH RECURSIVE n(x) AS (SELECT 100 UNION ALL SELECT x + 1 FROM n WHERE x < 130)
           INSERT INTO comments(id,issue_id,author_id,body_md,created_at,updated_at) SELECT x,3,1,'old',2,2 FROM n;",
        Scope::ISSUES,
    );
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pr { id: 3 }, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    let reading = active_pane(cx, handle, &ws);
    wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(3));

    // Commits, checks, desc, my 32 comments, the divider, bob's comment.
    assert_eq!(cx.read(|cx| reading.read(cx).shown.conversation.divider()), Some(35));
    // Scrolled to the divider; the end of the list stops it a little short.
    let top = cx.read(|cx| reading.read(cx).shown.conversation.top_entry());
    assert!((20..=35).contains(&top), "top entry {top}");
    assert_eq!(count(cx, handle, "new-since"), 1);
    // The commits are at the top; showing them scrolls there.
    reading.update(cx, |pane, cx| pane.set_tab(PaneTab::Commits, cx));
    assert_eq!(count(cx, handle, "new-Commits"), 1);
    assert_eq!(count(cx, handle, "new-Checks"), 0);

    // Opening it marks it viewed; the reload keeps the divider.
    wait_for(cx, "last_viewed_at", |cx| viewed(cx, 3).is_some_and(|at| at > 5));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| reading.read(cx).shown.conversation.divider()), Some(35));

    // Shown again later: nothing is new.
    reading.update(cx, |r, cx| {
        r.show(None, cx);
        r.show(Some((3, true)), cx);
    });
    wait_for(cx, "detail", |cx| detail_id(cx, &reading) == Some(3));
    assert_eq!(cx.read(|cx| reading.read(cx).shown.conversation.divider()), None);
    assert_eq!(count(cx, handle, "new-since"), 0);
    assert_eq!(count(cx, handle, "new-Commits"), 0);
}

/// Approve, then switch accounts within the Undo time: the approve goes out
/// as the first account, never as the one switched to.
#[gpui_kit::test]
fn a_switch_within_the_undo_time_sends_the_approve_as_the_first_account(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path());
    show(cx, handle, &ws, "101", 3);
    press_now(cx, handle, "a");
    assert!(payloads(cx, "submit_review").is_empty(), "waits for Undo");
    let first = cx.read(|cx| ws.read(cx).store().clone());
    let other_dir = tempfile::tempdir().unwrap();
    let other = cx.update(|cx| crate::accounts::Accounts::open(other_dir.path(), cx));

    cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.switch_to(other.clone(), window, cx))).unwrap();
    cx.run_until_parked();
    let kinds = |store: &Entity<crate::store::Store>, cx: &mut TestAppContext| -> Vec<String> {
        cx.read(|cx| {
            store.read(cx).db().read(|c| c.prepare("SELECT kind FROM action_queue")?.query_map([], |r| r.get(0))?.collect()).unwrap()
        })
    };
    let reviews = |kinds: Vec<String>| kinds.iter().filter(|k| *k == "submit_review").count();
    assert_eq!(reviews(kinds(&first, cx)), 1);
    assert!(kinds(&other, cx).is_empty(), "nothing goes to the other account");
    let shown = crate::test_support::shown_workspace(cx, handle);
    assert_eq!(cx.read(|cx| shown.read(cx).store().clone()), other);
    // The old workspace may still live, but it sends nothing twice.
    cx.executor().advance_clock(UNDO_DONE);
    cx.run_until_parked();
    assert_eq!(reviews(kinds(&first, cx)), 1);
}

// ---- what the line of the thread does (motion plan, A) ---------------------

fn thread_keys(cx: &mut TestAppContext, reading: &Entity<ReadingPane>) -> (Vec<String>, Vec<String>) {
    cx.read(|cx| reading.read(cx).shown.conversation.keys())
}

#[gpui_kit::test]
fn an_approve_is_on_the_line_until_undo(cx: &mut TestAppContext) {
    let (handle, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    let before = thread_keys(cx, &reading).0;
    press_now(cx, handle, "a");
    let (keys, new) = thread_keys(cx, &reading);
    assert_eq!((keys.last().map(String::as_str), new), (Some("approving"), vec!["approving".to_owned()]));
    click_now(cx, handle, "action-approve-undo");
    assert_eq!(thread_keys(cx, &reading).0, before);

    // Sent, its review takes the place.
    press_now(cx, handle, "a");
    cx.executor().advance_clock(UNDO_DONE);
    wait_for(cx, "the review", |cx| thread_keys(cx, &reading).0.last().is_some_and(|k| k.starts_with('r')));
    let keys = thread_keys(cx, &reading).0;
    assert_eq!(keys.len(), before.len() + 1, "{keys:?}");
}

#[gpui_kit::test]
fn a_merge_is_on_the_line_and_goes_when_github_refuses(cx: &mut TestAppContext) {
    let (_, reading, _dir) = open_item(cx, ViewRef::Pr { id: 3 }, 3);
    let before = thread_keys(cx, &reading).0;
    crate::test_support::write(cx, "UPDATE issues SET state = 'merged' WHERE id = 3", Scope::ISSUES);
    wait_for(cx, "merged", |cx| thread_keys(cx, &reading).1 == ["merged"]);
    crate::test_support::write(cx, "UPDATE issues SET state = 'open' WHERE id = 3", Scope::ISSUES);
    wait_for(cx, "open again", |cx| thread_keys(cx, &reading).0 == before);
}

/// Each motion runs once, by the clock of the thread and not of a row, and the
/// rows are there from its first frame.
#[gpui_kit::test]
fn the_line_plays_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(false));
    let (handle, reading, _dir) = open_item(cx, ViewRef::Issue { id: 1 }, 1);
    cx.update(|cx| cx.set_reduce_motion(false));
    let plays = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(!window.find_all("conversation-item").is_empty());
            reading.read(cx).shown.conversation.plays()
        })
        .unwrap()
    };
    plays(cx);
    cx.executor().advance_clock(crate::motion::THREAD * 2);
    assert!(!plays(cx));
    crate::test_support::write(cx, "INSERT INTO comments(id,issue_id,author_id,body_md,created_at,updated_at) VALUES (9,1,2,'more',5,5)", Scope::ISSUES);
    wait_for(cx, "the comment", |cx| thread_keys(cx, &reading).1 == ["c9"]);
    assert!(plays(cx));
    cx.executor().advance_clock(crate::motion::ARRIVE / 2);
    assert!(plays(cx));
    cx.executor().advance_clock(crate::motion::ARRIVE);
    assert!(!plays(cx));
    // The same rows again, as after each sync.
    crate::test_support::write(cx, "UPDATE issues SET updated_at = 11 WHERE id = 1", Scope::ISSUES);
    cx.run_until_parked();
    assert!(!plays(cx));
}
