use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, ElementId, Entity, TestAppContext};

use fl_types::{Action, ActionId, SyncError, SyncStatus, Task, TaskOf, TaskState};

use super::Activity;
use crate::sync_watch::SyncWatch;
use crate::test_support::{click, open_seeded, press, query_i64, start, wait_for};
use crate::workspace::Workspace;

/// Two pinned repositories, two comments GitHub refused, and two "Done" that
/// it refused in one go (their local rows were rolled back).
const SEED: &str = r#"
    INSERT INTO users(id, login) VALUES (1, 'me');
    INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R1','o','relay',0,1), (2,'R2','o','docs',0,1);
    INSERT INTO sync_state(key, last_synced_at) VALUES ('repo:1', 1), ('repo:2', 1);
    INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at)
      VALUES (1,'I',1,12,0,'open','an issue',1,0,10);
    INSERT INTO notifications(id,repo_id,subject_type,title,reason,unread,done,updated_at)
      VALUES ('1',1,'Issue','first','mention',1,0,1), ('2',1,'Issue','second','mention',1,0,1);
    INSERT INTO action_queue(id,kind,payload_json,target_table,target_id,state,attempts,next_attempt_at,last_error,created_at,summary) VALUES
      (5,'notification_done','{"kind":"notification_done","id":"1"}','notifications','1','failed',5,1,'GitHub 500: oops',3,'Done'),
      (6,'notification_done','{"kind":"notification_done","id":"2"}','notifications','2','failed',5,1,'GitHub 500: oops',3,'Done'),
      (7,'comment','{"kind":"comment","issue_id":1,"body_md":"first"}','issues',1,'failed',5,1,'GitHub 422: nope',1,'Comment on o/relay#12'),
      (8,'comment','{"kind":"comment","issue_id":1,"body_md":"second"}','issues',1,'failed',5,2,'GitHub 422: nope',2,'Comment on o/relay#12');"#;

struct Ui<'a> {
    cx: &'a mut TestAppContext,
    handle: AnyWindowHandle,
    ws: Entity<Workspace>,
    watch: Entity<SyncWatch>,
}

impl Ui<'_> {
    fn new<'a>(cx: &'a mut TestAppContext, dir: &std::path::Path, sql: &str) -> Ui<'a> {
        let (handle, ws) = open_seeded(cx, dir, sql);
        let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
        wait_for(cx, "the status", |cx| cx.read(|cx| watch.read(cx).auth().is_some()));
        Ui { cx, handle, ws, watch }
    }

    /// What a screen reader says about an element, if it is there.
    fn label(&mut self, id: impl Into<ElementId>) -> Option<String> {
        self.cx
            .update_window(self.handle, |_, window, cx| {
                window.render_frame(cx);
                window.try_find(id).map(|e| e.label().unwrap_or_default().to_owned())
            })
            .unwrap()
    }

    /// The labels of `(id, 0)`, `(id, 1)`, …
    fn list(&mut self, id: &'static str) -> Vec<String> {
        (0usize..).map_while(|ix| self.label((id, ix))).collect()
    }

    fn click(&mut self, id: impl Into<ElementId>) {
        click(self.cx, self.handle, id);
    }

    fn press(&mut self, key: &str) {
        press(self.cx, self.handle, key);
    }

    fn open(&mut self) -> bool {
        self.label("activity").is_some()
    }

    fn status(&mut self) -> SyncStatus {
        self.cx.read(|cx| self.watch.read(cx).status.clone().unwrap())
    }

    fn show(&mut self, status: SyncStatus, tasks: Vec<Task>) {
        self.cx.update(|cx| self.watch.update(cx, |w, cx| w.show_for_test(status, tasks, cx)));
        self.cx.run_until_parked();
    }

    fn wait(&mut self, what: &str, done: impl Fn(&SyncWatch) -> bool) {
        let watch = self.watch.clone();
        wait_for(self.cx, what, |cx| cx.read(|cx| done(watch.read(cx))));
    }

    /// Pass one second at a time; how often `entity` redrew.
    fn redraws<T: 'static>(&mut self, entity: &Entity<T>, secs: u32) -> usize {
        let count = std::rc::Rc::new(std::cell::Cell::new(0));
        let redraw = count.clone();
        let _watching = self.cx.update(|cx| cx.observe(entity, move |_, _| redraw.set(redraw.get() + 1)));
        for _ in 0..secs {
            self.cx.executor().advance_clock(std::time::Duration::from_secs(1));
            self.cx.run_until_parked();
        }
        count.get()
    }
}

/// A comment on "relay #n".
fn task(n: u32, state: TaskState) -> Task {
    let action = Action::Comment { issue_id: 1, body_md: "text".into() };
    Task {
        key: format!("comment:{n}"),
        what: TaskOf::Change { action, ids: vec![ActionId::from(n)] },
        place: format!("relay #{n}"),
        total: 1,
        sent: 0,
        state,
    }
}

fn refused() -> TaskState {
    TaskState::Refused(SyncError::Other("GitHub 422: nope".into()))
}

/// One row of the table in the plan: the line under the name, the sentence in
/// the panel, and the ring in the rail.
#[gpui_kit::test]
fn the_line_the_panel_and_the_ring_say_the_state(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), SEED);
    let quiet = SyncStatus { failed_actions: 0, last_synced_at: Some(1), ..ui.status() };
    let until = fl_sync::now() + 600;
    let paused = format!("Paused until {}", crate::text::clock(until));
    let mut failed = quiet.clone();
    failed.sources.iter_mut().find(|s| matches!(s.source, fl_types::SyncSource::Repo { .. })).unwrap().error = Some(SyncError::NoAccess);
    let table = [
        (quiet.clone(), "Up to date", "Up to date", false),
        (SyncStatus { repos_synced: 1, ..quiet.clone() }, "Syncing 1 of 2", "Syncing 1 of 2", true),
        (SyncStatus { pending_actions: 3, ..quiet.clone() }, "Sending 3 changes", "Sending 3 changes", true),
        (SyncStatus { problem: Some(SyncError::Offline), ..quiet.clone() }, "Offline", "Offline. Showing saved data", true),
        (SyncStatus { problem: Some(SyncError::Limit { until }), ..quiet.clone() }, &paused, &paused, true),
        (failed, "1 not synced", "1 repository did not sync", true),
        (SyncStatus { failed_actions: 1, ..quiet.clone() }, "1 not saved", "1 change was not saved", true),
    ];
    for (status, line, sentence, ring) in table {
        ui.show(status, Vec::new());
        assert_eq!(ui.label("sync-line").as_deref(), Some(line));
        ui.press("ctrl-j");
        assert_eq!(ui.label("activity-state").as_deref(), Some(sentence));
        ui.press("ctrl-j");
        assert_eq!(ui.label("sync-ring"), None, "only in the rail");
        ui.press("ctrl-b");
        assert_eq!(ui.label("sync-line"), None, "only in the sidebar");
        assert_eq!(ui.label("sync-ring"), ring.then(|| line.to_owned()));
        ui.press("ctrl-b");
    }
}

#[gpui_kit::test]
fn signed_out_offers_the_sign_in(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = crate::test_support::open_with(cx, dir.path(), "", crate::test_support::NO_GITHUB, None);
    let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
    let mut ui = Ui { cx, handle, ws, watch };
    let ws = ui.ws.clone();
    wait_for(ui.cx, "the dialog", |cx| cx.read(|cx| ws.read(cx).sign_in().is_some()));
    ui.click("signin-close");
    assert_eq!(ui.label("sync-sign-in").as_deref(), Some("Sign in to sync"));
    ui.press("ctrl-j");
    assert_eq!(ui.label("activity-state").as_deref(), Some("Sign in to sync"));
    assert_eq!(ui.label("activity-sync"), None);
    ui.click("activity-sign-in");
    assert!(ui.cx.read(|cx| ws.read(cx).sign_in().is_some()));
    assert!(!ui.open(), "the dialog takes its place");
}

#[gpui_kit::test]
fn try_again_and_discard_what_was_refused(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), SEED);
    ui.wait("the tasks", |w| w.rows().0.len() == 3);
    let (first, second, batch) = ("Comment not sent, relay #12", "Comment not sent, relay #12", "2 not marked as done, Inbox");
    assert_eq!(ui.list("tray-task"), [batch, first, second]);
    ui.click("tray");
    assert_eq!(ui.label("tray"), None, "the panel shows them now");
    assert_eq!(ui.list("task"), [batch, first, second]);
    assert_eq!(ui.label(("task-reason", 1usize)).as_deref(), Some("GitHub 422: nope. Your change was undone here."));

    // Try again: it is in the queue, and shows on the item.
    ui.click(("task-retry", 1usize));
    ui.wait("7 waits", |w| w.rows().0.iter().filter(|r| r.reason.is_some()).count() == 2);
    assert_eq!(query_i64(ui.cx, "SELECT COUNT(*) FROM action_queue WHERE id = 7 AND state = 'pending'"), 1);
    assert_eq!(query_i64(ui.cx, "SELECT COUNT(*) FROM comments WHERE issue_id = 1 AND body_md = 'first'"), 1);
    assert_eq!(ui.list("task"), [batch, second, "Send comment, relay #12"]);

    // The buttons of a batch are for all of it.
    ui.click(("task-discard", 0usize));
    ui.wait("5 and 6 are gone", |w| w.rows().0.len() == 2);
    assert_eq!(query_i64(ui.cx, "SELECT COUNT(*) FROM action_queue WHERE id IN (5, 6)"), 0);
    ui.click(("task-discard", 0usize));
    ui.wait("8 is gone", |w| w.rows().0.len() == 1);
    assert_eq!(query_i64(ui.cx, "SELECT COUNT(*) FROM action_queue"), 1);
    assert!(ui.cx.read(|cx| ui.watch.read(cx).notice().is_none()));
}

#[gpui_kit::test]
fn the_closed_tray_shows_three_and_counts_the_rest(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), "");
    let status = ui.status();
    assert_eq!(ui.label("tray"), None, "nothing to wait for");

    let waiting = |n: u32| (1..=n).map(|n| task(n, TaskState::Waits)).collect::<Vec<_>>();
    ui.show(status.clone(), waiting(4));
    assert_eq!((ui.list("tray-task").len(), ui.label("tray-more")), (4, None));

    let mut tasks = waiting(5);
    tasks[3].state = TaskState::Runs;
    tasks[4].state = refused();
    ui.show(status, tasks);
    // The most urgent one is at the avatar.
    assert_eq!(ui.list("tray-task"), ["Comment not sent, relay #5", "Sending comment, relay #4", "Send comment, relay #1"]);
    assert_eq!(ui.label("tray-more").as_deref(), Some("2 more"));
    let tops = ui
        .cx
        .update_window(ui.handle, |_, window, _| {
            let top = |id: ElementId| window.find(id).bounds().top();
            [top("tray-more".into()), top(("tray-task", 2usize).into()), top(("tray-task", 0usize).into()), top("nav-account".into())]
        })
        .unwrap();
    assert!(tops.is_sorted(), "{tops:?}");
}

/// Only a change of which nothing was sent can be taken back.
#[gpui_kit::test]
fn a_change_that_waits_has_cancel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), "");
    let status = ui.status();
    ui.press("ctrl-j");
    let source = Task { what: TaskOf::Source(fl_types::SyncSource::Inbox), ..task(1, TaskState::Waits) };
    let table = [
        (task(1, TaskState::Waits), true),
        (Task { total: 3, ..task(1, TaskState::Waits) }, true),
        (Task { total: 3, sent: 1, ..task(1, TaskState::Waits) }, false),
        (task(1, TaskState::Runs), false),
        (task(1, refused()), false),
        (task(1, TaskState::Over { at: fl_sync::now() }), false),
        (source, false),
    ];
    for (task, cancels) in table {
        ui.show(status.clone(), vec![task.clone()]);
        assert_eq!(ui.label(("task-cancel", 0usize)).is_some(), cancels, "{task:?}");
    }
}

#[gpui_kit::test]
fn the_pinned_rows_keep_their_height_beside_the_tray(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let repos: String = (1..=20)
        .map(|id| format!("INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES ({id},'R{id}','o','r{id}',0,1);"))
        .collect();
    let mut ui = Ui::new(cx, dir.path(), &repos);
    let status = ui.status();
    let height = |ui: &mut Ui| {
        let find = |window: &mut gpui_kit::Window, cx: &mut gpui_kit::App| {
            window.render_frame(cx);
            window.find("nav-pinned-1").bounds().size.height
        };
        ui.cx.update_window(ui.handle, |_, window, cx| find(window, cx)).unwrap()
    };
    let expected = gpui_kit::px(30.);
    ui.show(status.clone(), Vec::new());
    assert_eq!(height(&mut ui), expected);
    ui.show(status, (1..=5).map(|n| task(n, TaskState::Waits)).collect());
    assert_eq!(height(&mut ui), expected);
}

/// A task that is over keeps its check mark for a moment, then it is one of
/// the earlier ones in the panel.
#[gpui_kit::test]
fn a_task_that_is_over_leaves_after_a_moment(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), "");
    let status = ui.status();
    let over = || task(1, TaskState::Over { at: fl_sync::now() });
    ui.show(status.clone(), vec![task(1, TaskState::Runs)]);
    let tasks = vec![over()];
    ui.show(status.clone(), tasks.clone());
    assert_eq!(ui.list("tray-task"), ["Comment sent, relay #1"]);
    ui.cx.executor().advance_clock(std::time::Duration::from_secs(2));
    // Another change of the status does not make it new.
    ui.show(status, tasks);
    assert_eq!(ui.list("tray-task").len(), 1);
    ui.cx.executor().advance_clock(std::time::Duration::from_millis(1100));
    ui.cx.run_until_parked();
    assert_eq!(ui.label("tray"), None);
    ui.press("ctrl-j");
    assert_eq!((ui.list("task").len(), ui.list("task-earlier")), (0, vec!["Comment sent, relay #1".into()]));
}

#[gpui_kit::test]
fn the_panel_opens_and_closes_by_key_and_mouse(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (handle, ws) = start(cx, dir.path(), SEED);
    let watch = cx.read(|cx| ws.read(cx).sync_watch().clone());
    let mut ui = Ui { cx, handle, ws, watch };
    let focus = |ui: &mut Ui| ui.cx.update_window(ui.handle, |_, window, cx| window.focused(cx)).unwrap();
    let before = focus(&mut ui);
    assert!(before.is_some());
    ui.press("ctrl-j");
    assert!(ui.open());
    assert_ne!(focus(&mut ui), before);
    ui.press("escape");
    assert!(!ui.open());
    assert_eq!(focus(&mut ui), before);

    ui.click("sync-line");
    assert!(ui.open());
    // A row of the page behind it.
    ui.click(("queue-row", 0usize));
    assert!(!ui.open());
    assert_eq!(focus(&mut ui), before);

    // Another popup takes its place.
    ui.press("ctrl-j");
    ui.press("ctrl-k");
    assert!(!ui.open());
    ui.press("ctrl-j");
    assert!(ui.open());
}

/// In the rail the account menu opens the panel.
#[gpui_kit::test]
fn the_account_menu_opens_the_panel(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), SEED);
    ui.press("ctrl-b");
    ui.click("nav-account");
    // The account, a line, "Add account…", "Sign out" and a line stand before it.
    ui.cx
        .update_window(ui.handle, |_, window, cx| {
            window.within("popup-menu").click(5usize, cx);
            window.render_frame(cx);
        })
        .unwrap();
    ui.cx.run_until_parked();
    assert!(ui.open());
    ui.press("escape");
    assert!(!ui.open());
}

#[gpui_kit::test]
fn the_sources_unfold_with_their_age_or_reason(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), SEED);
    let mut status = ui.status();
    let now = fl_sync::now();
    for source in &mut status.sources {
        source.last_synced_at = Some(now - 120);
    }
    status.sources.last_mut().unwrap().error = Some(SyncError::NoAccess);
    ui.show(status, Vec::new());
    ui.press("ctrl-j");
    assert_eq!(ui.list("activity-source"), [""; 0]);
    ui.click("activity-sources");
    let list = ui.list("activity-source");
    assert_eq!((list[0].as_str(), list.last().unwrap().as_str()), ("Inbox, 2 min ago", "relay, Not synced"));
    let why = ui.label(("activity-source-reason", list.len() - 1)).unwrap();
    assert!(why.contains("access"), "{why}");
    ui.click("activity-sources");
    assert_eq!(ui.list("activity-source"), [""; 0]);
}

/// The ages in seconds move while the panel shows them; the window behind it
/// redraws once a minute.
#[gpui_kit::test]
fn only_the_panel_counts_seconds(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), SEED);
    let mut status = ui.status();
    let synced = |status: &mut SyncStatus, ago: i64| {
        let at = fl_sync::now() - ago;
        status.sources.iter_mut().for_each(|s| s.last_synced_at = Some(at));
    };
    synced(&mut status, 0);
    ui.show(status.clone(), Vec::new());
    let watch = ui.watch.clone();
    let quiet = ui.redraws(&watch, 120);
    assert_eq!(quiet, 2);
    ui.press("ctrl-j");
    let panel: Entity<Activity> = ui.cx.read(|cx| ui.ws.read(cx).activity().unwrap());
    let each_second = ui.redraws(&panel, 5);
    assert_eq!(each_second, 5);
    // The redraw that takes "59 s" to "1 min".
    synced(&mut status, 60);
    ui.show(status.clone(), Vec::new());
    assert_eq!(ui.redraws(&panel, 1), 1);
    synced(&mut status, 3600);
    ui.show(status, Vec::new());
    let none = ui.redraws(&panel, 5);
    assert_eq!(none, 0);
}

/// A notice shows at once over the page; Close dismisses it.
#[gpui_kit::test]
fn a_notice_opens_the_toast(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(cx, dir.path(), SEED);
    assert_eq!(ui.label("sync-toast"), None, "what the tray shows is no toast");
    let store = ui.cx.read(|cx| ui.ws.read(cx).store().clone());
    ui.cx.update(|cx| crate::store::Store::notice(&store, "GitHub 502: bad gateway", cx));
    assert!(ui.label("sync-toast").is_some());
    ui.click("sync-toast-close");
    assert_eq!(ui.label("sync-toast"), None);
    assert!(ui.cx.read(|cx| ui.watch.read(cx).notice().is_none()));
}
