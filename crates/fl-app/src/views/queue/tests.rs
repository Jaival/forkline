use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Entity, Focusable as _, TestAppContext};

use super::*;
use crate::test_support::{active, click, drop_table, label, press, press_now, start, tabs, type_text, wait_for};
use crate::view_ref::ViewRef;
use crate::motion::{NEW_ROW as NEW_TIME, ROW as ROW_TIME, SELECT as SELECT_TIME};
use crate::views::list_view::ListView;
use crate::workspace::Workspace;

const SEED: &str = "
    INSERT INTO users(id, login) VALUES (1, 'me'), (2, 'bob');
    INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1), (2,'R','o','b',0,1);
    INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at) VALUES
      (1,'I',1,1,0,'open','an issue',1,0,10),
      (3,'I',2,1,1,'open','a pull request',2,0,30);
    INSERT INTO notifications(id,repo_id,subject_type,issue_id,title,reason,unread,done,updated_at) VALUES
      ('rev',2,'PullRequest',3,'t','review_requested',1,0,50),
      ('men1',1,'Issue',1,'t','mention',1,0,90),
      ('men2',1,'Issue',1,'t','mention',0,0,80),
      ('sub',1,'Issue',1,'t','subscribed',1,0,100),
      ('rel',2,'Release',NULL,'t','subscribed',1,0,10);";

pub(super) fn row(key: &str, group: QueueGroup) -> QueueRow {
    QueueRow {
        key: key.into(),
        group,
        issue_id: None,
        repo_id: 1,
        repo: "o/a".into(),
        number: None,
        is_pr: false,
        state: None,
        draft: false,
        title: String::new(),
        author: None,
        checks: None,
        updated_at: 0,
        unread: false,
        reason: None,
        bot: false,
    }
}

fn queue_of(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) -> Entity<Queue> {
    let list = active::<ListView>(cx, handle, ws);
    cx.read(|cx| list.read(cx).queue.clone())
}

fn selected(cx: &mut TestAppContext, queue: &Entity<Queue>) -> Option<String> {
    cx.read(|cx| queue.read(cx).selected_key().map(str::to_owned))
}

/// With real font metrics, every control of the Inbox header and filter row,
/// and every row's number, stays inside the list, from the narrowest list to
/// the widest text. The filter field keeps its minimum width.
#[test]
fn the_inbox_fits_its_list_at_every_width_and_text_size() {
    use crate::fonts::Fonts;

    crate::test_support::with_real_text("the_inbox_fits_its_list_at_every_width_and_text_size", |cx| {
        let dir = tempfile::tempdir().unwrap();
        let sql = format!(
            "{SEED} UPDATE repos SET owner = 'forkline-demo', name = 'project-' || id || '-with-a-long-name';
             UPDATE issues SET number = 12345; UPDATE users SET login = 'somebody-with-a-long-login' WHERE id = 2;"
        );
        let (handle, ws) = start(cx, dir.path(), &sql);
        for percent in [100, 140] {
            cx.update(|cx| {
                cx.set_global(Fonts { size: percent, ..Fonts::default() });
                crate::fonts::apply(cx);
            });
            for view in [ViewRef::Inbox, ViewRef::Pulls { repo_id: Some(2) }] {
                cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.open(view.clone(), window, cx))).unwrap();
                for width in [1400., 1000., 800.] {
                    cx.simulate_window_resize(handle, size(px(width), px(700.)));
                    for _ in 0..3 {
                        cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
                        cx.run_until_parked();
                    }
                    let who = format!("{view:?} at {width} px, {percent} %");
                    cx.update_window(handle, |_, window, _| {
                        let row = window.find(("queue-row", 0usize)).bounds();
                        // The row's inset is 8 px on each side.
                        let (left, right) = (row.left() - px(8.), row.right() + px(8.));
                        for id in ["queue-repo-filter", "queue-more", "queue-filter", "queue-unread"] {
                            let b = window.find(id).bounds();
                            assert!(b.left() >= left && b.right() <= right, "{who}: {id} {b:?} is outside {left:?}..{right:?}");
                        }
                        let field = window.find("queue-filter").bounds().size.width;
                        let min = px(160. * f32::from(percent) / 100.);
                        assert!(field >= min - px(1.), "{who}: the filter field is {field:?}");
                        let numbers = window.find_all(("queue-number", 0usize));
                        assert_eq!(numbers.len(), 1, "{who}: a number");
                        // The row's own padding is 12 px.
                        assert!(numbers[0].bounds().right() <= row.right() - px(12.), "{who}: number {:?}", numbers[0].bounds());
                    })
                    .unwrap();
                }
            }
        }
    });
}

/// An author shows whole or not at all, never as a sliver of it.
#[test]
fn an_author_shows_whole_or_not_at_all() {
    crate::test_support::with_real_text("an_author_shows_whole_or_not_at_all", |cx| {
        let mut seen = Vec::new();
        for name in ["web", "project-with-a-name", "project-with-a-longer-name"] {
            let dir = tempfile::tempdir().unwrap();
            let sql = format!("{SEED} UPDATE repos SET owner = 'forkline', name = '{name}-' || id; UPDATE users SET login = 'somebody-long-' || id;");
            let (handle, ws) = start(cx, dir.path(), &sql);
            cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Inbox, window, cx))).unwrap();
            for width in (800..1400).step_by(50) {
                cx.simulate_window_resize(handle, size(px(width as f32), px(700.)));
                for _ in 0..3 {
                    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
                    cx.run_until_parked();
                }
                cx.update_window(handle, |_, window, _| {
                    let author = &window.find_all(("queue-author", 0usize))[0];
                    // The dot and "somebody-long-2" take more than 80 px.
                    assert!(author.bounds().size.width > px(80.), "{name} at {width} px: {:?}", author.bounds());
                    let number = window.find_all(("queue-number", 0usize))[0].bounds();
                    let same_line = author.bounds().center().y < number.bottom();
                    assert_eq!(author.visible(), same_line, "{name} at {width} px");
                    seen.push(author.visible());
                })
                .unwrap();
            }
        }
        assert!(seen.contains(&true) && seen.contains(&false), "both cases occur");
    });
}

#[gpui_kit::test]
fn done_all_hides_rows_and_undo_brings_them_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    let ix = QueueGroup::ALL.iter().position(|g| *g == QueueGroup::Mentioned).unwrap();
    cx.update_window(handle, |_, window, cx| window.click(("queue-group-done", ix), cx)).unwrap();
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| queue.read(cx).keys().len()), 3, "both mentions hide");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("queue-undo-button", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(UNDO_DONE);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| queue.read(cx).keys().len()), 5);
    assert_eq!(crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue"), 0);
}

/// Without a wait for the undo time: closing the window, or only quitting.
#[gpui_kit::test]
fn quitting_sends_a_waiting_done_all(cx: &mut TestAppContext) {
    let seed = format!(
        "{SEED} UPDATE notifications SET id = '601' WHERE id = 'men1'; UPDATE notifications SET id = '602' WHERE id = 'men2';"
    );
    let queued = |cx: &mut TestAppContext| crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue");
    let ix = QueueGroup::ALL.iter().position(|g| *g == QueueGroup::Mentioned).unwrap();
    for close in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (handle, ws) = start(cx, dir.path(), &seed);
        drop(ws);
        click(cx, handle, ("queue-group-done", ix));
        assert_eq!(queued(cx), 0);
        if close {
            cx.update_window(handle, |_, window, _| window.remove_window()).unwrap();
            cx.run_until_parked();
        } else {
            cx.quit();
        }
        assert_eq!(queued(cx), 2, "window closed: {close}");
    }
}

/// The tray says how long, and can take it back too.
#[gpui_kit::test]
fn the_tray_counts_down_a_done_all(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let seed = format!(
        "{SEED} UPDATE notifications SET id = '601' WHERE id = 'men1'; UPDATE notifications SET id = '602' WHERE id = 'men2';
        INSERT INTO sync_state(key, last_synced_at) SELECT 'repo:' || id, 1 FROM repos;"
    );
    let (handle, ws) = start(cx, dir.path(), &seed);
    let queue = queue_of(cx, handle, &ws);
    let ix = QueueGroup::ALL.iter().position(|g| *g == QueueGroup::Mentioned).unwrap();
    let first = |cx: &mut TestAppContext, id: &'static str| label(cx, handle, (id, 0usize));
    wait_for(cx, "the status", |cx| label(cx, handle, "sync-line").as_deref() != Some("Loading…"));

    click(cx, handle, ("queue-group-done", ix));
    assert_eq!(first(cx, "tray-task").as_deref(), Some("Mark 2 as done, Sends in 6 s"));
    assert_eq!(label(cx, handle, "sync-line").as_deref(), Some("Sending 2 changes"));
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    press(cx, handle, "ctrl-j");
    assert_eq!(first(cx, "task").as_deref(), Some("Mark 2 as done, Sends in 5 s"));
    click(cx, handle, ("task-undo", 0usize));
    cx.run_until_parked();
    assert_eq!(first(cx, "task"), None);
    assert_eq!(label(cx, handle, "queue-undo-button"), None);
    assert_eq!(cx.read(|cx| queue.read(cx).keys().len()), 5);
    press(cx, handle, "ctrl-j");

    // The other way round: the Undo at the list takes it out of the tray.
    click(cx, handle, ("queue-group-done", ix));
    assert!(first(cx, "tray-task").is_some());
    click(cx, handle, "queue-undo-button");
    assert_eq!(first(cx, "tray-task"), None);
    cx.executor().advance_clock(UNDO_DONE);
    cx.run_until_parked();
    assert_eq!(crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue"), 0);

    // After the time the queue has it. The tray is never empty between.
    click(cx, handle, ("queue-group-done", ix));
    cx.executor().advance_clock(UNDO_DONE);
    wait_for(cx, "it is in the queue", |cx| {
        let task = first(cx, "tray-task").expect("a task");
        task == "Mark 2 as done, Inbox"
    });
    assert_eq!(crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue"), 2);
    assert_eq!(label(cx, handle, ("tray-task", 1usize)), None);
}

/// "Done all" where one action cannot go in (`men2` is not a GitHub thread
/// id, like a notification sync dropped meanwhile): the other is sent, the
/// footer says so, and the row comes back.
#[gpui_kit::test]
fn done_all_reports_actions_that_did_not_go_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let seed = format!("{SEED} UPDATE notifications SET id = '601' WHERE id = 'men1';");
    let (handle, ws) = start(cx, dir.path(), &seed);
    let queue = queue_of(cx, handle, &ws);
    let ix = QueueGroup::ALL.iter().position(|g| *g == QueueGroup::Mentioned).unwrap();
    cx.update_window(handle, |_, window, cx| window.click(("queue-group-done", ix), cx)).unwrap();
    cx.run_until_parked();
    cx.executor().advance_clock(UNDO_DONE);
    let footer = cx.read(|cx| ws.read(cx).sync_watch().clone());
    crate::test_support::wait_for(cx, "the footer notice", |cx| cx.read(|cx| footer.read(cx).notice().is_some()));
    let notice = cx.read(|cx| footer.read(cx).notice().unwrap().to_string());
    assert!(notice.starts_with("Marked 1 of 2 done. 1 failed: "), "{notice}");
    assert_eq!(crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue WHERE kind = 'notification_done'"), 1);
    crate::test_support::wait_for(cx, "men2 is back", |cx| {
        cx.read(|cx| queue.read(cx).keys().contains(&"men2") && !queue.read(cx).keys().contains(&"601"))
    });
}

#[gpui_kit::test]
fn done_merged_closed_sends_after_the_undo_time(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // GitHub thread ids are numbers; the action queue needs one.
    let seed = format!("{SEED} UPDATE issues SET state = 'merged' WHERE id = 3; UPDATE notifications SET id = '501' WHERE id = 'rev';");
    let (handle, ws) = start(cx, dir.path(), &seed);
    let queue = queue_of(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| {
        window.click("queue-more", cx);
        window.render_frame(cx);
        window.within("popup-menu").click(0usize, cx);
    })
    .unwrap();
    cx.run_until_parked();
    // Only `501` belongs to the merged PR #3.
    assert!(!cx.read(|cx| queue.read(cx).keys().contains(&"501")));
    assert_eq!(cx.read(|cx| queue.read(cx).keys().len()), 4);
    assert_eq!(crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue"), 0);
    cx.executor().advance_clock(UNDO_DONE);
    crate::test_support::wait_for(cx, "done sent", |cx| {
        crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue WHERE kind = 'notification_done'") == 1
    });
}

#[gpui_kit::test]
fn empty_review_requests_point_to_home(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), "");
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Reviews, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    let queue = queue_of(cx, handle, &ws);
    assert_eq!(cx.read(|cx| queue.read(cx).empty_text()), "No review requests. PRs on your repos are on Home.");
}

#[gpui_kit::test]
fn an_empty_list_says_when_the_first_sync_runs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // A pinned repo without its `repo:<id>` stamp: the first deep sync runs.
    let (handle, ws) = start(cx, dir.path(), "INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1);");
    let queue = queue_of(cx, handle, &ws);
    assert_eq!(cx.read(|cx| queue.read(cx).empty_text()), "Still syncing\u{2026}");
    crate::test_support::write(cx, "INSERT INTO sync_state(key, last_synced_at) VALUES ('repo:1', 1)", Scope::SYNC);
    assert_eq!(cx.read(|cx| queue.read(cx).empty_text()), "Inbox is empty");
}

#[gpui_kit::test]
fn an_empty_filter_result_offers_to_clear_the_filter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let seed = format!("{SEED} INSERT INTO sync_state(key, last_synced_at) SELECT 'repo:' || id, 1 FROM repos;");
    let (handle, ws) = start(cx, dir.path(), &seed);
    let queue = queue_of(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| {
        queue.update(cx, |q, cx| q.set_filter_text("nothing-has-this-text", window, cx));
    })
    .unwrap();
    crate::test_support::wait_for(cx, "no rows", |cx| cx.read(|cx| queue.read(cx).keys().is_empty()));
    assert_eq!(cx.read(|cx| queue.read(cx).empty_text()), "No items match this filter.");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("queue-empty-clear", cx);
    })
    .unwrap();
    crate::test_support::wait_for(cx, "rows", |cx| cx.read(|cx| !queue.read(cx).keys().is_empty()));
}

#[test]
fn flatten_puts_one_header_per_group() {
    use QueueGroup::*;
    let rows = [row("a", ReviewRequested), row("b", ReviewRequested), row("c", Mentioned), row("d", Other)];
    assert_eq!(
        flatten(&rows, false, &HashSet::new()),
        [
            Item::Header(ReviewRequested),
            Item::Row(0),
            Item::Row(1),
            Item::Header(Mentioned),
            Item::Row(2),
            Item::Header(Other),
            Item::Row(3),
        ]
    );
    assert!(flatten(&[], false, &HashSet::new()).is_empty());
}

#[gpui_kit::test]
fn inbox_shows_seeded_rows_in_group_order(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    cx.read(|cx| assert_eq!(queue.read(cx).keys(), ["rev", "men1", "men2", "sub", "rel"]));
}

#[gpui_kit::test]
fn j_and_k_move_the_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    assert_eq!(selected(cx, &queue), None);
    press_now(cx, handle, "j");
    press_now(cx, handle, "j");
    press_now(cx, handle, "k");
    assert_eq!(selected(cx, &queue).as_deref(), Some("rev"));
    press_now(cx, handle, "k");
    assert_eq!(selected(cx, &queue).as_deref(), Some("rev"));
    // `rev` ends the first group; `men1` starts the next.
    press_now(cx, handle, "down");
    assert_eq!(selected(cx, &queue).as_deref(), Some("men1"));
    press_now(cx, handle, "up");
    assert_eq!(selected(cx, &queue).as_deref(), Some("rev"));
}

#[gpui_kit::test]
fn k_with_no_selection_selects_the_first_row(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    press_now(cx, handle, "k");
    assert_eq!(selected(cx, &queue).as_deref(), Some("rev"));
}

#[gpui_kit::test]
fn enter_opens_a_pull_request(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    press_now(cx, handle, "j");
    press_now(cx, handle, "enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx, &ws), ["Inbox", "*#1 a pull request"]);
}

#[gpui_kit::test]
fn enter_opens_an_issue(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    press_now(cx, handle, "j");
    press_now(cx, handle, "j");
    press_now(cx, handle, "enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx, &ws), ["Inbox", "*#1 an issue"]);
}

#[gpui_kit::test]
fn enter_on_a_row_without_an_item_does_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    for _ in 0..5 {
        press_now(cx, handle, "j");
    }
    press_now(cx, handle, "enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx, &ws), ["*Inbox"]);
}

/// The reading pane says it while nothing is selected.
#[gpui_kit::test]
fn the_summary_counts_the_rows_of_the_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let summary = |cx: &mut TestAppContext, queue: &Entity<Queue>| {
        cx.read(|cx| queue.read(cx).summary()).map(|(first, rest)| format!("{first} {rest}"))
    };
    let inbox = queue_of(cx, handle, &ws);
    assert_eq!(summary(cx, &inbox).as_deref(), Some("4 unread of 5 in the inbox"));

    cx.update_window(handle, |_, window, cx| inbox.update(cx, |q, cx| q.set_filter_text("is:pr", window, cx))).unwrap();
    assert_eq!(summary(cx, &inbox), None, "not counted yet");
    crate::test_support::wait_for(cx, "the counts", |cx| cx.read(|cx| inbox.read(cx).counts_ready));
    assert_eq!(summary(cx, &inbox).as_deref(), Some("1 item with this filter"));

    cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.open(ViewRef::Issues { repo_id: None }, window, cx))).unwrap();
    let issues = queue_of(cx, handle, &ws);
    assert_eq!(summary(cx, &issues).as_deref(), Some("1 item in Issues"));
}

#[gpui_kit::test]
fn a_failed_read_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), "");
    let queue = queue_of(cx, handle, &ws);
    cx.read(|cx| assert_eq!(queue.read(cx).empty_text(), "Inbox is empty"));
    // A table the queue reads is gone: the reload fails.
    crate::test_support::write(cx, "DROP TABLE notifications;", Scope::INBOX);
    cx.read(|cx| assert_eq!(queue.read(cx).empty_text(), "Could not read the local cache."));
}

#[gpui_kit::test]
fn click_selects_and_double_click_opens(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| window.click(("queue-row", 1usize), cx)).unwrap();
    assert_eq!(selected(cx, &queue).as_deref(), Some("men1"));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.double_click(("queue-row", 0usize), cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(tabs(cx, &ws), ["Inbox", "*#1 a pull request"]);
}

#[gpui_kit::test]
fn selection_shows_in_the_reading_pane(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let list = active::<ListView>(cx, handle, &ws);
    let reading = cx.read(|cx| list.read(cx).reading.clone());
    cx.read(|cx| assert!(reading.read(cx).item.is_none()));
    press_now(cx, handle, "j");
    press_now(cx, handle, "j");
    cx.read(|cx| assert_eq!(reading.read(cx).item.as_ref().map(|r| r.key.as_str()), Some("men1")));
}

#[gpui_kit::test]
fn pulls_load_a_second_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let sql = "
        INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1);
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 150)
        INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,created_at,updated_at)
          SELECT i,'I',1,i,1,'open','pr',0,i FROM n;";
    let (handle, ws) = start(cx, dir.path(), sql);
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pulls { repo_id: None }, window, cx));
    })
    .unwrap();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    let queue = queue_of(cx, handle, &ws);
    cx.read(|cx| assert_eq!(queue.read(cx).rows.items.len(), 100));
    queue.update(cx, |q, cx| q.rows.load_more(cx));
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(queue.read(cx).rows.items.len(), 150);
        assert!(!queue.read(cx).rows.has_more());
    });
}

#[gpui_kit::test]
fn reload_keeps_the_selection_by_key(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    press_now(cx, handle, "j");
    press_now(cx, handle, "j");
    assert_eq!(selected(cx, &queue).as_deref(), Some("men1"));
    cx.update(|cx| {
        crate::accounts::Accounts::active(cx)
            .read(cx)
            .db()
            .write(|c| {
                c.execute(
                    "INSERT INTO notifications(id,repo_id,subject_type,issue_id,title,reason,unread,done,updated_at) \
                     VALUES ('new',2,'PullRequest',3,'t','review_requested',1,0,500)",
                    [],
                )
            })
            .unwrap();
    });
    queue.update(cx, |q, cx| q.reload(cx));
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(queue.read(cx).keys(), ["new", "rev", "men1", "men2", "sub", "rel"]);
        assert_eq!(queue.read(cx).selected_key(), Some("men1"));
    });
}

#[gpui_kit::test]
fn repo_filter_keeps_that_repos_rows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    press_now(cx, handle, "j");
    queue.update(cx, |q, cx| q.set_repo(Some(1), cx));
    cx.read(|cx| {
        assert_eq!(queue.read(cx).keys(), ["men1", "men2", "sub"]);
        assert_eq!(queue.read(cx).selected_key(), None);
    });
}

#[gpui_kit::test]
fn picking_a_repo_names_the_tab(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pulls { repo_id: None }, window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    let queue = queue_of(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| queue.update(cx, |q, cx| q.pick_repo(Some(2), window, cx))).unwrap();
    cx.run_until_parked();
    assert_eq!(tabs(cx, &ws), ["Inbox", "*o/b: Pull requests"]);
    cx.update_window(handle, |_, window, cx| queue.update(cx, |q, cx| q.pick_repo(None, window, cx))).unwrap();
    cx.run_until_parked();
    assert_eq!(tabs(cx, &ws), ["Inbox", "*Pull requests"]);
}

/// Index the seeded issues, so the `/` filter finds their words.
fn index(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::accounts::Accounts::active(cx)
            .read(cx)
            .db()
            .write(|c| {
                fl_search::index_issue(c, 1)?;
                fl_search::index_issue(c, 3)
            })
            .unwrap();
    });
}

/// `(input focused, queue focused)`.
fn focus_of(cx: &mut TestAppContext, handle: AnyWindowHandle, queue: &Entity<Queue>) -> (bool, bool) {
    cx.update_window(handle, |_, window, cx| {
        let queue = queue.read(cx);
        (queue.input().focus_handle(cx).is_focused(window), queue.focus.is_focused(window))
    })
    .unwrap()
}

fn focus_queue(cx: &mut TestAppContext, handle: AnyWindowHandle, queue: &Entity<Queue>) {
    cx.update_window(handle, |_, window, cx| window.focus(&queue.read(cx).focus.clone(), cx)).unwrap();
}

#[gpui_kit::test]
fn slash_focuses_the_query_bar(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    focus_queue(cx, handle, &queue);
    press_now(cx, handle, "/");
    assert_eq!(focus_of(cx, handle, &queue), (true, false));
    // Typing `j` goes to the input, not to the list.
    type_text(cx, handle, "j");
    assert_eq!(selected(cx, &queue), None);
    cx.read(|cx| assert_eq!(queue.read(cx).filter(), "j"));
}

#[gpui_kit::test]
fn typing_filters_the_rows_and_clears_the_selection(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    index(cx);
    let queue = queue_of(cx, handle, &ws);
    press_now(cx, handle, "j");
    assert_eq!(selected(cx, &queue).as_deref(), Some("rev"));
    press_now(cx, handle, "/");
    type_text(cx, handle, "pull");
    cx.read(|cx| assert_eq!(queue.read(cx).keys(), ["rev"]));
    assert_eq!(selected(cx, &queue), None);
    cx.read(|cx| {
        assert!(queue.read(cx).counts_ready);
        assert!(queue.read(cx).rows.first_page_ms.is_some());
    });
    // The first `j` after the filter selects the first filtered row.
    press_now(cx, handle, "enter");
    press_now(cx, handle, "j");
    assert_eq!(selected(cx, &queue).as_deref(), Some("rev"));
}

#[gpui_kit::test]
fn escape_clears_the_filter_and_returns_the_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    index(cx);
    let queue = queue_of(cx, handle, &ws);
    press_now(cx, handle, "/");
    type_text(cx, handle, "pull");
    cx.read(|cx| assert_eq!(queue.read(cx).keys(), ["rev"]));
    press_now(cx, handle, "escape");
    cx.run_until_parked();
    assert_eq!(focus_of(cx, handle, &queue), (false, true));
    cx.read(|cx| {
        assert_eq!(queue.read(cx).filter(), "");
        assert_eq!(queue.read(cx).input().read(cx).value(), "");
        assert_eq!(queue.read(cx).keys(), ["rev", "men1", "men2", "sub", "rel"]);
    });
    press_now(cx, handle, "j");
    assert_eq!(selected(cx, &queue).as_deref(), Some("rev"));
}

#[gpui_kit::test]
fn enter_keeps_the_filter_and_returns_the_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    index(cx);
    let queue = queue_of(cx, handle, &ws);
    press_now(cx, handle, "/");
    type_text(cx, handle, "issue");
    press_now(cx, handle, "enter");
    cx.run_until_parked();
    assert_eq!(focus_of(cx, handle, &queue), (false, true));
    cx.read(|cx| {
        assert_eq!(queue.read(cx).filter(), "issue");
        assert_eq!(queue.read(cx).keys(), ["men1", "men2", "sub"]);
    });
    press_now(cx, handle, "j");
    assert_eq!(selected(cx, &queue).as_deref(), Some("men1"));
    // The key `enter` of the list did not run: no tab opened.
    assert_eq!(tabs(cx, &ws), ["*Inbox"]);
}

#[gpui_kit::test]
fn slash_from_the_reading_pane_reaches_the_queue(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    let list = active::<ListView>(cx, handle, &ws);
    let reading = cx.read(|cx| list.read(cx).reading.clone());
    cx.update_window(handle, |_, window, cx| window.focus(&reading.read(cx).focus.clone(), cx)).unwrap();
    press_now(cx, handle, "/");
    assert_eq!(focus_of(cx, handle, &queue), (true, false));
}

#[gpui_kit::test]
fn save_view_writes_a_row_and_the_queue_lists_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    index(cx);
    let queue = queue_of(cx, handle, &ws);
    // An empty filter saves nothing.
    cx.update_window(handle, |_, window, cx| window.dispatch_action(Box::new(SaveView), cx)).unwrap();
    cx.run_until_parked();
    cx.read(|cx| assert!(queue.read(cx).view_queries().is_empty()));
    press_now(cx, handle, "/");
    type_text(cx, handle, "issue");
    cx.update_window(handle, |_, window, cx| window.dispatch_action(Box::new(SaveView), cx)).unwrap();
    cx.run_until_parked();
    let saved = cx.update(|cx| crate::accounts::Accounts::active(cx).read(cx).db().read(views::list).unwrap());
    assert_eq!(saved.len(), 1);
    assert_eq!((saved[0].name.as_str(), saved[0].query.as_str(), saved[0].kind), ("issue", "issue", QueueKind::Inbox));
    cx.read(|cx| assert_eq!(queue.read(cx).view_queries(), ["issue"]));
}

#[gpui_kit::test]
fn set_filter_filters_a_list_view(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    index(cx);
    let queue = queue_of(cx, handle, &ws);
    let list = active::<ListView>(cx, handle, &ws);
    let view: gpui_kit::AnyView = list.clone().into();
    let done = cx.update_window(handle, |_, window, cx| crate::views::set_filter(&view, "pull", window, cx)).unwrap();
    assert!(done);
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(queue.read(cx).keys(), ["rev"]);
        assert_eq!(queue.read(cx).input().read(cx).value(), "pull");
    });
    let other: gpui_kit::AnyView = cx.read(|cx| list.read(cx).reading.clone()).into();
    let done = cx.update_window(handle, |_, window, cx| crate::views::set_filter(&other, "x", window, cx)).unwrap();
    assert!(!done);
}

#[gpui_kit::test]
fn a_data_change_reload_keeps_the_filter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    index(cx);
    let queue = queue_of(cx, handle, &ws);
    let view: gpui_kit::AnyView = active::<ListView>(cx, handle, &ws).into();
    cx.update_window(handle, |_, window, cx| crate::views::set_filter(&view, "issue", window, cx)).unwrap();
    cx.run_until_parked();
    cx.update(|cx| Store::emit_changed(&crate::accounts::Accounts::active(cx), Scope::INBOX, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(queue.read(cx).filter(), "issue");
        assert_eq!(queue.read(cx).keys(), ["men1", "men2", "sub"]);
        assert!(queue.read(cx).counts_ready);
    });
}

#[test]
fn toggle_term_adds_and_removes_one_word() {
    assert_eq!(toggle_term("", UNREAD), "is:unread");
    assert_eq!(toggle_term("bug ", UNREAD), "bug is:unread");
    assert_eq!(toggle_term("bug is:unread label:x", UNREAD), "bug label:x");
    assert_eq!(toggle_term("IS:UNREAD", UNREAD), "");
    // `-is:unread` is another word: the button adds the positive one.
    assert_eq!(toggle_term("-is:unread", UNREAD), "-is:unread is:unread");
}

#[gpui_kit::test]
fn the_unread_button_keeps_unread_notifications(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    let click = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.click("queue-unread", cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    click(cx);
    cx.read(|cx| {
        assert_eq!(queue.read(cx).filter(), "is:unread");
        assert_eq!(queue.read(cx).input().read(cx).value(), "is:unread");
        // `men2` is read; `rel` has no cached issue but its flag still counts.
        assert_eq!(queue.read(cx).keys(), ["rev", "men1", "sub", "rel"]);
    });
    click(cx);
    cx.read(|cx| {
        assert_eq!(queue.read(cx).filter(), "");
        assert_eq!(queue.read(cx).keys(), ["rev", "men1", "men2", "sub", "rel"]);
    });
}

#[gpui_kit::test]
fn g_and_the_grouped_item_switch_to_one_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    cx.read(|cx| {
        assert!(!queue.read(cx).flat());
        assert_eq!(queue.read(cx).keys(), ["rev", "men1", "men2", "sub", "rel"]);
        assert_eq!(queue.read(cx).headers(), 3);
    });
    press_now(cx, handle, "g");
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(queue.read(cx).flat());
        // Newest first, no group headers.
        assert_eq!(queue.read(cx).keys(), ["sub", "men1", "men2", "rev", "rel"]);
        assert_eq!(queue.read(cx).headers(), 0);
    });
    cx.update_window(handle, |_, window, cx| {
        window.click("queue-more", cx);
        window.render_frame(cx);
        // After "Mark done" and a separator.
        window.within("popup-menu").click(2usize, cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(!queue.read(cx).flat());
        assert_eq!(queue.read(cx).keys(), ["rev", "men1", "men2", "sub", "rel"]);
    });
}

#[gpui_kit::test]
fn g_works_from_the_reading_pane_and_keeps_the_filter(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    let list = active::<ListView>(cx, handle, &ws);
    cx.update_window(handle, |_, window, cx| {
        queue.update(cx, |q, cx| q.set_filter_text("is:unread", window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    // Focus in the reading pane: the list view forwards `g` to the queue.
    cx.update_window(handle, |_, window, cx| {
        let focus = list.read(cx).reading.read(cx).focus.clone();
        window.focus(&focus, cx);
        window.render_frame(cx);
    })
    .unwrap();
    press_now(cx, handle, "g");
    cx.run_until_parked();
    cx.read(|cx| {
        assert!(queue.read(cx).flat());
        assert_eq!(queue.read(cx).filter(), "is:unread");
        assert_eq!(queue.read(cx).keys(), ["sub", "men1", "rev", "rel"]);
    });
}

#[gpui_kit::test]
fn switching_theme_keeps_the_selection(cx: &mut TestAppContext) {
    use crate::theme::ActivePalette as _;
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    press_now(cx, handle, "j");
    press_now(cx, handle, "j");
    let before = selected(cx, &queue);
    assert!(before.is_some());
    cx.read(|cx| assert!(cx.palette().dark));
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.toggle_theme(window, cx));
        window.render_frame(cx);
    })
    .unwrap();
    cx.read(|cx| {
        assert!(!cx.palette().dark, "the palette follows the mode");
        assert!(!gpui_kit::component::Theme::global(cx).is_dark());
        assert_eq!(gpui_kit::component::Theme::global(cx).background, crate::theme::Choices::default().light.bg);
    });
    assert_eq!(selected(cx, &queue), before);
}

#[gpui_kit::test]
fn home_offers_merge_all_green_for_green_bot_prs(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    // PR 3 waits on checks: not counted.
    let seed = format!(
        "{} INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at) VALUES
           (3,'P3',1,3,1,'open','Bump c',3,0,30);
         INSERT INTO pr_details(issue_id,base_ref,head_ref,base_oid,head_oid,check_state,mergeable) VALUES
           (3,'m','h','b','h3','PENDING','MERGEABLE');",
        crate::merge_batch::tests::SEED
    );
    let (handle, ws) = crate::test_support::start_on(cx, dir.path(), &seed, ViewRef::Home);
    let queue = queue_of(cx, handle, &ws);
    assert_eq!(cx.read(|cx| queue.read(cx).green().to_vec()), vec![1, 2]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("queue-merge-green", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    let dialog = cx.read(|cx| ws.read(cx).merge_batch().cloned()).expect("the dialog opens");
    assert_eq!(cx.read(|cx| dialog.read(cx).rows().len()), 2);
    // Nothing is sent before Confirm.
    assert_eq!(crate::test_support::query_i64(cx, "SELECT count(*) FROM action_queue"), 0);
}

/// A new filter or another repository shows its first rows, not the place
/// the old rows were scrolled to.
#[gpui_kit::test]
fn a_new_filter_or_repo_scrolls_to_the_top(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let sql = "
        INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1);
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 90)
        INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,created_at,updated_at)
          SELECT i,'I',1,i,1,'open','pr',0,i FROM n;";
    let (handle, ws) = start(cx, dir.path(), sql);
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pulls { repo_id: None }, window, cx));
    })
    .unwrap();
    let queue = queue_of(cx, handle, &ws);
    let draw = |cx: &mut TestAppContext| {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
        cx.read(|cx| queue.read(cx).scroll.base_handle().offset().y)
    };
    let scroll_down = |cx: &mut TestAppContext| {
        queue.update(cx, |q, cx| {
            q.scroll.scroll_to_item(60, ScrollStrategy::Top);
            cx.notify();
        });
        assert!(draw(cx) < px(0.), "scrolled down");
    };
    draw(cx);
    scroll_down(cx);
    cx.update_window(handle, |_, window, cx| queue.update(cx, |q, cx| q.set_filter_text("is:open", window, cx))).unwrap();
    assert_eq!(draw(cx), px(0.), "a new filter");
    scroll_down(cx);
    queue.update(cx, |q, cx| q.set_repo(Some(1), cx));
    assert_eq!(draw(cx), px(0.), "another repository");
}

/// A repository pinned while the list is open joins its repo filter.
#[gpui_kit::test]
fn a_repo_pinned_later_is_in_the_filter_menu(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), &format!("{SEED} UPDATE repos SET pinned = 0 WHERE id = 2;"));
    let queue = queue_of(cx, handle, &ws);
    let names = |cx: &mut TestAppContext| {
        cx.read(|cx| queue.read(cx).repos.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>())
    };
    assert_eq!(names(cx), ["o/a"]);
    crate::test_support::write(cx, "UPDATE repos SET pinned = 1 WHERE id = 2;", Scope::REPOS);
    assert_eq!(names(cx), ["o/a", "o/b"]);
}

#[gpui_kit::test]
fn a_failed_save_view_shows_a_notice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    index(cx);
    let trigger = "CREATE TRIGGER t BEFORE INSERT ON saved_views BEGIN SELECT RAISE(ABORT, 'disk full'); END;";
    crate::test_support::write(cx, trigger, Scope::VIEWS);
    press_now(cx, handle, "/");
    type_text(cx, handle, "issue");
    cx.update_window(handle, |_, window, cx| window.dispatch_action(Box::new(SaveView), cx)).unwrap();
    cx.run_until_parked();
    assert!(notice(cx, &ws).contains("disk full"));
}

/// The text of the notice on show.
fn notice(cx: &mut TestAppContext, ws: &Entity<Workspace>) -> String {
    cx.read(|cx| ws.read(cx).sync_watch().read(cx).notice().map(|n| n.to_string()).unwrap_or_default())
}

#[gpui_kit::test]
fn a_failed_done_all_shows_a_notice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    drop_table(cx, "notifications");
    queue.update(cx, |q, cx| q.done_all(None, false, cx));
    cx.run_until_parked();
    let text = notice(cx, &ws);
    assert!(text.starts_with("Cannot mark as done: "), "{text}");
}

/// A next page that cannot be read says so once; the list does not ask for it
/// again on every frame.
#[gpui_kit::test]
fn a_failed_next_page_shows_a_notice(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let sql = "
        INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1);
        WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 150)
        INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,created_at,updated_at)
          SELECT i,'I',1,i,1,'open','pr',0,i FROM n;";
    let (handle, ws) = start(cx, dir.path(), sql);
    cx.update_window(handle, |_, window, cx| {
        ws.update(cx, |ws, cx| ws.open(ViewRef::Pulls { repo_id: None }, window, cx));
    })
    .unwrap();
    let queue = queue_of(cx, handle, &ws);
    drop_table(cx, "issues");
    queue.update(cx, |q, cx| q.rows.load_more(cx));
    cx.run_until_parked();
    let text = notice(cx, &ws);
    assert!(text.starts_with("Cannot load more rows: "), "{text}");
    queue.update(cx, |q, cx| {
        assert_eq!(q.rows.items.len(), 100, "the loaded rows stay");
        q.rows.load_more(cx);
        assert!(!q.rows.is_loading(), "no second try before a reload");
    });
}

/// The page of the empty inbox plays when the last row goes, not when the inbox
/// was empty already or other rows were asked for.
#[gpui_kit::test]
fn the_empty_page_plays_when_the_last_row_goes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let queue = queue_of(cx, handle, &ws);
    let plays = |cx: &mut TestAppContext| cx.read(|cx| queue.read(cx).emptied.is_some());
    queue.update(cx, |q, cx| q.set_repo(Some(999), cx));
    assert!(cx.read(|cx| queue.read(cx).keys().is_empty()) && !plays(cx));
    queue.update(cx, |q, cx| q.set_repo(None, cx));
    queue.update(cx, |q, cx| q.done_all(None, false, cx));
    assert!(plays(cx));
    queue.update(cx, |q, cx| q.undo_done(cx));
    crate::test_support::wait_for(cx, "the rows", |cx| cx.read(|cx| !queue.read(cx).keys().is_empty()));
    assert!(!plays(cx));
}

#[gpui_kit::test]
fn the_first_sync_says_how_many_repositories_are_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, _) = start(
        cx,
        dir.path(),
        "INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1), (2,'R','o','b',0,1);",
    );
    let status = |cx: &mut TestAppContext| crate::test_support::label(cx, handle, "first-sync");
    assert_eq!(status(cx).as_deref(), Some("0 of 2 repositories"));
    crate::test_support::write(cx, "INSERT INTO sync_state(key, last_synced_at) VALUES ('repo:1', 1)", Scope::SYNC);
    crate::test_support::wait_for(cx, "the next one", |cx| status(cx).as_deref() == Some("1 of 2 repositories"));
    crate::test_support::write(cx, "INSERT INTO sync_state(key, failed_at) VALUES ('repo:2', 1)", Scope::SYNC);
    crate::test_support::wait_for(cx, "the end", |cx| status(cx).is_none());
}

/// The heights of the list's items now, after a frame.
fn heights(cx: &mut TestAppContext, handle: AnyWindowHandle, queue: &Entity<Queue>) -> Vec<f32> {
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    cx.read(|cx| queue.read(cx).sizes.iter().map(|s| f32::from(s.height)).collect())
}

/// The Inbox of [`SEED`] with the animations on.
fn start_moving(cx: &mut TestAppContext, dir: &std::path::Path, sql: &str) -> (AnyWindowHandle, Entity<Queue>) {
    let (handle, ws) = start(cx, dir, sql);
    cx.update(|cx| cx.set_reduce_motion(false));
    let queue = queue_of(cx, handle, &ws);
    (handle, queue)
}

const ROW_H: f32 = ROW_HEIGHT;
const HEAD: f32 = GROUP_HEADER;

/// B1: the row stays as a copy while its height goes to 0, its group's header
/// with it when it was the last one.
#[gpui_kit::test]
fn a_done_row_closes_its_gap(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, queue) = start_moving(cx, dir.path(), SEED);
    press(cx, handle, "j");
    press(cx, handle, "e");
    wait_for(cx, "the next row", |cx| selected(cx, &queue).as_deref() == Some("men1"));
    assert_eq!(heights(cx, handle, &queue), [HEAD, ROW_H, HEAD, ROW_H, ROW_H, HEAD, ROW_H, ROW_H]);
    cx.executor().advance_clock(ROW_TIME / 2);
    let half = heights(cx, handle, &queue);
    assert!(half[0] > 0. && half[0] < HEAD && half[1] > 0. && half[1] < ROW_H, "{half:?}");
    assert_eq!(half[2..], [HEAD, ROW_H, ROW_H, HEAD, ROW_H, ROW_H]);
    cx.executor().advance_clock(ROW_TIME);
    assert_eq!(heights(cx, handle, &queue), [HEAD, ROW_H, ROW_H, HEAD, ROW_H, ROW_H]);
}

/// Keys do not wait for a row to leave.
#[gpui_kit::test]
fn a_quick_e_e_e_marks_three_items_done(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, queue) = start_moving(cx, dir.path(), SEED);
    press(cx, handle, "j");
    for next in ["men1", "men2", "sub"] {
        press(cx, handle, "e");
        wait_for(cx, "the next row", |cx| selected(cx, &queue).as_deref() == Some(next));
    }
    cx.read(|cx| assert_eq!(queue.read(cx).keys(), ["sub", "rel"]));
    // The last change shows, the two before it were cut short.
    assert_eq!(cx.read(|cx| queue.read(cx).moving.as_ref().unwrap().gone.len()), 2, "men2 and its header");
}

/// B2 in the middle of B1: the rows open again from the height they have.
#[gpui_kit::test]
fn undo_while_rows_leave_opens_them_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, queue) = start_moving(cx, dir.path(), SEED);
    queue.update(cx, |q, cx| q.done_all(Some(QueueGroup::Mentioned), false, cx));
    heights(cx, handle, &queue);
    cx.executor().advance_clock(ROW_TIME / 4);
    let closing = heights(cx, handle, &queue);
    assert!(closing[3] > 0. && closing[3] < ROW_H, "{closing:?}");
    queue.update(cx, |q, cx| q.undo_done(cx));
    wait_for(cx, "the rows", |cx| cx.read(|cx| queue.read(cx).keys().len()) == 5);
    assert_eq!(heights(cx, handle, &queue), closing, "no jump");
    cx.read(|cx| assert!(queue.read(cx).openness(Item::Row(1)).is_some_and(|(_, side)| side), "from the side"));
    cx.executor().advance_clock(ROW_TIME);
    assert_eq!(heights(cx, handle, &queue), [HEAD, ROW_H, HEAD, ROW_H, ROW_H, HEAD, ROW_H, ROW_H]);
}

/// More than three rows at once go without an animation.
#[gpui_kit::test]
fn a_large_batch_does_not_move(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, queue) = start_moving(cx, dir.path(), SEED);
    queue.update(cx, |q, cx| q.done_all(None, false, cx));
    cx.read(|cx| assert!(queue.read(cx).items.is_empty() && queue.read(cx).moving.is_none()));
    assert!(heights(cx, handle, &queue).is_empty());
}

/// B4: at the top the new row opens. In a scrolled list the rows on screen stay
/// where they are, and a count leads to the new ones.
#[gpui_kit::test]
fn a_new_notification_opens_or_is_counted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let sql = format!(
        "{SEED} WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60)
         INSERT INTO notifications(id,repo_id,subject_type,title,reason,unread,done,updated_at)
           SELECT 'n' || i, 2, 'Release', 't', 'subscribed', 1, 0, 1000 - i FROM n;"
    );
    let (handle, queue) = start_moving(cx, dir.path(), &sql);
    let insert = |cx: &mut TestAppContext, id: &str| {
        let sql = format!(
            "INSERT INTO notifications(id,repo_id,subject_type,issue_id,title,reason,unread,done,updated_at)
             VALUES ('{id}',2,'PullRequest',3,'t','review_requested',1,0,5000);"
        );
        crate::test_support::write(cx, &sql, Scope::INBOX);
        let id = id.to_owned();
        wait_for(cx, "the new row", |cx| cx.read(|cx| queue.read(cx).keys().contains(&id.as_str())));
    };
    insert(cx, "top");
    assert_eq!(heights(cx, handle, &queue)[..3], [HEAD, 0., ROW_H]);
    cx.executor().advance_clock(NEW_TIME);
    assert_eq!(heights(cx, handle, &queue)[..3], [HEAD, ROW_H, ROW_H]);
    assert_eq!(cx.read(|cx| queue.read(cx).news), 0);

    queue.update(cx, |q, cx| {
        q.scroll.scroll_to_item(40, ScrollStrategy::Top);
        cx.notify();
    });
    heights(cx, handle, &queue);
    // Where the row "n30" is on screen.
    let on_screen = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
        cx.read(|cx| {
            let q = queue.read(cx);
            let ix = q.rows.items.iter().position(|r| r.key == "n30").unwrap();
            q.top_of(q.items.iter().position(|i| *i == Item::Row(ix)).unwrap()) + q.scroll.offset().y
        })
    };
    let before = on_screen(cx);
    insert(cx, "above");
    assert_eq!(on_screen(cx), before);
    cx.read(|cx| assert!(queue.read(cx).moving.is_none() && queue.read(cx).news == 1));
    click(cx, handle, "queue-news");
    heights(cx, handle, &queue);
    cx.read(|cx| assert!(queue.read(cx).news == 0 && queue.read(cx).scroll.offset().y == px(0.)));
}

/// B3: one press glides, a held key jumps.
#[gpui_kit::test]
fn the_selection_glides_and_a_held_key_jumps(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, queue) = start_moving(cx, dir.path(), SEED);
    let gliding = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
        cx.read(|cx| queue.read(cx).rows.glides_from())
    };
    press(cx, handle, "j");
    assert_eq!(gliding(cx), None, "nothing to come from");
    cx.executor().advance_clock(SELECT_TIME * 3);
    press(cx, handle, "j");
    // From the place of "rev", below its header.
    assert_eq!(gliding(cx), Some(1));
    cx.executor().advance_clock(SELECT_TIME / 3);
    press(cx, handle, "j");
    assert_eq!(gliding(cx), None, "a held key");
    assert_eq!(selected(cx, &queue).as_deref(), Some("men2"));
    cx.executor().advance_clock(SELECT_TIME * 3);
    press(cx, handle, "k");
    assert!(gliding(cx).is_some());
    cx.executor().advance_clock(SELECT_TIME);
    assert_eq!(gliding(cx), None, "it is there");
}
