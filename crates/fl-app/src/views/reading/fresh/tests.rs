use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fl_types::{CheckState, Scope};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, VisualTestContext, WindowVisibility};
use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::test_support::{active, label, open_online, press, query_i64, wait_for, write};
use crate::view_ref::ViewRef;
use crate::views::reading::tests::{panes, select};
use crate::workspace::{AWAY, Workspace};

/// PR 1 with a check that runs, and issues 2 and 3; never fetched.
const SEED: &str = "
    INSERT INTO users(id, login) VALUES (1, 'me');
    INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1,'R','o','a',0);
    INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,author_id,created_at,updated_at) VALUES
      (1,'P1',1,1,1,'open','a pull request',1,0,30), (2,'I2',1,2,0,'open','an issue',1,0,20), (3,'I3',1,3,0,'open','another',1,0,10);
    INSERT INTO pr_details(issue_id,base_ref,head_ref,base_oid,head_oid,check_state) VALUES (1,'main','topic','b1','h1','PENDING');
    INSERT INTO notifications(id,repo_id,subject_type,issue_id,title,reason,unread,done,updated_at) VALUES
      ('102',1,'Issue',2,'t','mention',0,0,20), ('103',1,'Issue',3,'t','mention',0,0,10);";

/// A GitHub that knows the items of `SEED`. Keep the runtime alive.
struct Hub {
    rt: tokio::runtime::Runtime,
    server: MockServer,
    /// The combined check state of PR 1.
    checks: Arc<Mutex<&'static str>>,
}

impl Hub {
    fn new(checks: &'static str) -> Self {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let checks = Arc::new(Mutex::new(checks));
        let state = checks.clone();
        let answer = move |r: &Request| {
            let body: Value = r.body_json().unwrap();
            let nodes: Vec<Value> = body["variables"]["ids"].as_array().unwrap().iter().map(|id| node(id.as_str().unwrap(), *state.lock().unwrap())).collect();
            ResponseTemplate::new(200).set_body_json(json!({ "data": { "nodes": nodes } }))
        };
        let server = rt.block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(body_string_contains("nodes(ids:$ids)"))
                .respond_with(answer)
                .mount(&server)
                .await;
            server
        });
        Self { rt, server, checks }
    }

    /// The items asked for, in order.
    fn asked(&self) -> Vec<String> {
        let requests = self.rt.block_on(self.server.received_requests()).unwrap();
        let bodies = requests.iter().filter_map(|r| r.body_json::<Value>().ok());
        bodies.filter_map(|b| b["variables"]["ids"][0].as_str().map(str::to_owned)).collect()
    }

    /// How often sync asked for the user's repositories.
    fn passes(&self) -> usize {
        let requests = self.rt.block_on(self.server.received_requests()).unwrap();
        requests.iter().filter(|r| r.url.path() == "/user/repos").count()
    }
}

fn node(id: &str, checks: &str) -> Value {
    let number: i64 = id[1..].parse().unwrap();
    let runs = json!({ "__typename": "CheckRun", "databaseId": 1, "name": "ci", "status": "IN_PROGRESS" });
    let contexts = if checks == "PENDING" { vec![runs] } else { Vec::new() };
    json!({
        "id": id, "databaseId": number, "number": number, "title": format!("fetched {id}"), "state": "OPEN",
        "__typename": if id.starts_with('P') { "PullRequest" } else { "Issue" },
        "createdAt": "1970-01-01T00:00:00Z", "updatedAt": "1970-01-01T00:00:00Z",
        "repository": { "databaseId": 1 }, "headRefOid": "h1",
        "head": { "nodes": [{ "commit": { "oid": "h1", "statusCheckRollup": { "state": checks, "contexts": { "nodes": contexts } } } }] },
    })
}

fn open_view(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>, view: ViewRef) {
    cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.open(view, window, cx))).unwrap();
}

fn open_pr(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) -> Entity<ReadingPane> {
    open_view(cx, handle, ws, ViewRef::Pr { id: 1 });
    active::<ReadingPane>(cx, handle, ws)
}

/// Let `time` pass, and draw. In a test only a drawn frame runs `render`.
fn pass(cx: &mut TestAppContext, handle: AnyWindowHandle, time: Duration) {
    cx.run_until_parked();
    cx.executor().advance_clock(time);
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    cx.run_until_parked();
}

/// The pane shows a read of `title`, has its answer, and waits `wait` for its
/// next ask.
fn shows(cx: &mut TestAppContext, pane: &Entity<ReadingPane>, title: &str, wait: Option<Duration>) {
    wait_for(cx, &format!("{title}, then {wait:?}"), |cx| {
        cx.read(|cx| {
            let shown = &pane.read(cx).shown;
            let next = match &shown.ask {
                Ask::No => None,
                Ask::After(wait, _) => Some(*wait),
                Ask::Now => return false,
            };
            next == wait && shown.asking.is_none() && shown.detail.as_ref().is_some_and(|d| d.row().title == title)
        })
    });
}

#[gpui_kit::test]
fn an_item_opens_from_the_cache_and_is_then_fetched(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("SUCCESS");
    let (handle, ws) = open_online(cx, dir.path(), SEED, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    shows(cx, &pane, "a pull request", Some(SETTLE));
    assert!(hub.asked().is_empty());
    pass(cx, handle, SETTLE);
    // The check ended and `updated_at` did not move.
    shows(cx, &pane, "fetched P1", None);
    assert_eq!(cx.read(|cx| pane.read(cx).check_state()), Some(CheckState::Success));
    // Fresh: opening it again asks for nothing.
    open_view(cx, handle, &ws, ViewRef::Settings);
    open_view(cx, handle, &ws, ViewRef::Pr { id: 1 });
    pass(cx, handle, SETTLE);
    assert_eq!(hub.asked(), ["P1"]);
    // A minute later it is not.
    write(cx, "UPDATE issues SET fetched_at = fetched_at - 60", Scope::ISSUES);
    shows(cx, &pane, "fetched P1", None);
    open_view(cx, handle, &ws, ViewRef::Settings);
    cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.go_back(window, cx))).unwrap();
    pass(cx, handle, SETTLE);
    wait_for(cx, "the second request", |_| hub.asked() == ["P1", "P1"]);
    // It had no news, and the item is fresh all the same.
    shows(cx, &pane, "fetched P1", None);
    open_view(cx, handle, &ws, ViewRef::Settings);
    open_view(cx, handle, &ws, ViewRef::Pr { id: 1 });
    pass(cx, handle, SETTLE);
    pass(cx, handle, SETTLE);
    assert_eq!(hub.asked(), ["P1", "P1"]);
}

#[gpui_kit::test]
fn running_checks_are_asked_for_until_they_end(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("PENDING");
    let (handle, ws) = open_online(cx, dir.path(), SEED, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    shows(cx, &pane, "a pull request", Some(SETTLE));
    pass(cx, handle, SETTLE);
    shows(cx, &pane, "fetched P1", Some(CHECKS_EVERY));
    pass(cx, handle, CHECKS_EVERY - Duration::from_secs(1));
    assert_eq!(hub.asked().len(), 1);
    pass(cx, handle, Duration::from_secs(1));
    shows(cx, &pane, "fetched P1", Some(CHECKS_EVERY));
    assert_eq!(hub.asked().len(), 2);

    // Behind another view it asks for nothing.
    open_view(cx, handle, &ws, ViewRef::Settings);
    pass(cx, handle, CHECKS_EVERY);
    pass(cx, handle, CHECKS_EVERY);
    assert_eq!(hub.asked().len(), 2);

    *hub.checks.lock().unwrap() = "SUCCESS";
    open_view(cx, handle, &ws, ViewRef::Pr { id: 1 });
    pass(cx, handle, Duration::ZERO);
    shows(cx, &pane, "fetched P1", None);
    pass(cx, handle, CHECKS_EVERY);
    assert_eq!(hub.asked().len(), 3);
}

/// The page stays as it is: only the checks say that newer ones may come.
#[gpui_kit::test]
fn the_checks_show_that_they_are_fetched(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("PENDING");
    let seed = format!("{SEED} INSERT INTO checks(id, repo_id, commit_oid, name, status) VALUES (1, 1, 'h1', 'ci', 'IN_PROGRESS');");
    let (handle, ws) = open_online(cx, dir.path(), &seed, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    let fetched = |cx: &mut TestAppContext| label(cx, handle, "pr-checks-fetched");
    shows(cx, &pane, "a pull request", Some(SETTLE));
    assert_eq!(label(cx, handle, "pr-checks-strip").as_deref(), Some(""));
    assert_eq!(fetched(cx), None);

    // GitHub does not answer while this is held.
    let answer = hub.checks.lock().unwrap();
    pass(cx, handle, SETTLE);
    assert_eq!(fetched(cx).as_deref(), Some("Asking GitHub for newer checks"));
    drop(answer);
    shows(cx, &pane, "fetched P1", Some(CHECKS_EVERY));
    assert_eq!(label(cx, handle, "pr-checks-strip").as_deref(), Some(""));
    assert_eq!(fetched(cx), None);

    // No answer ends it too.
    hub.rt.block_on(hub.server.reset());
    pass(cx, handle, CHECKS_EVERY);
    shows(cx, &pane, "fetched P1", Some(CHECKS_EVERY));
    assert_eq!(fetched(cx), None);
}

/// Pressing F5 while the pane asks already: the older answer is not the end.
#[gpui_kit::test]
fn the_checks_wait_for_the_last_answer(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("PENDING");
    // GitHub fails each request, but only when its gate opens.
    let gates = Arc::new([Mutex::new(()), Mutex::new(())]);
    let requests = Arc::new(AtomicUsize::new(0));
    let (held, count) = (gates.clone(), requests.clone());
    let fail = move |_: &Request| {
        drop(held[count.fetch_add(1, Ordering::SeqCst)].lock().unwrap());
        ResponseTemplate::new(500)
    };
    hub.rt.block_on(async {
        hub.server.reset().await;
        let mock = Mock::given(method("POST")).and(path("/graphql")).and(body_string_contains("nodes(ids:$ids)"));
        mock.respond_with(fail).mount(&hub.server).await;
    });
    let seed = format!("{SEED} INSERT INTO checks(id, repo_id, commit_oid, name, status) VALUES (1, 1, 'h1', 'ci', 'IN_PROGRESS');");
    let (handle, ws) = open_online(cx, dir.path(), &seed, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    let fetched = |cx: &mut TestAppContext| label(cx, handle, "pr-checks-fetched").is_some();
    shows(cx, &pane, "a pull request", Some(SETTLE));
    let [first, second] = gates.each_ref().map(|gate| gate.lock().unwrap());
    pass(cx, handle, SETTLE);
    press(cx, handle, "f5");
    pass(cx, handle, Duration::ZERO);
    drop(first);
    wait_for(cx, "the second request", |_| requests.load(Ordering::SeqCst) == 2);
    pass(cx, handle, Duration::ZERO);
    assert!(fetched(cx));
    drop(second);
    wait_for(cx, "the end of the ring", |cx| !fetched(cx));
}

#[gpui_kit::test]
fn a_hidden_window_asks_for_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("PENDING");
    let (handle, ws) = open_online(cx, dir.path(), SEED, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    shows(cx, &pane, "a pull request", Some(SETTLE));
    pass(cx, handle, SETTLE);
    shows(cx, &pane, "fetched P1", Some(CHECKS_EVERY));

    cx.simulate_window_visibility_change(handle, WindowVisibility::Hidden);
    pass(cx, handle, CHECKS_EVERY);
    pass(cx, handle, CHECKS_EVERY);
    assert_eq!(hub.asked().len(), 1);

    cx.simulate_window_visibility_change(handle, WindowVisibility::Visible);
    pass(cx, handle, Duration::ZERO);
    shows(cx, &pane, "fetched P1", Some(CHECKS_EVERY));
    assert_eq!(hub.asked().len(), 2);
}

/// Without an answer the pane keeps the cached item and asks again in time.
#[gpui_kit::test]
fn a_failed_request_is_repeated_in_time(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("PENDING");
    hub.rt.block_on(hub.server.reset());
    let (handle, ws) = open_online(cx, dir.path(), SEED, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    shows(cx, &pane, "a pull request", Some(SETTLE));
    pass(cx, handle, SETTLE);
    shows(cx, &pane, "a pull request", Some(CHECKS_EVERY));
    assert_eq!(hub.asked().len(), 1);
}

#[gpui_kit::test]
fn moving_through_a_queue_asks_for_the_item_it_ends_on(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("SUCCESS");
    let (handle, ws) = open_online(cx, dir.path(), SEED, &hub.server.uri());
    pass(cx, handle, Duration::ZERO);
    let (queue, pane) = panes(cx, handle, &ws);
    select(cx, handle, &queue, "102");
    shows(cx, &pane, "an issue", Some(SETTLE));
    select(cx, handle, &queue, "103");
    shows(cx, &pane, "another", Some(SETTLE));
    pass(cx, handle, SETTLE);
    shows(cx, &pane, "fetched I3", None);
    assert_eq!(hub.asked(), ["I3"]);
}

#[gpui_kit::test]
fn coming_back_to_the_window_fetches_an_old_item(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("SUCCESS");
    let (handle, ws) = open_online(cx, dir.path(), SEED, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    shows(cx, &pane, "a pull request", Some(SETTLE));
    pass(cx, handle, SETTLE);
    shows(cx, &pane, "fetched P1", None);
    let away = |cx: &mut TestAppContext, time| {
        VisualTestContext::from_window(handle, cx).deactivate_window();
        write(cx, "UPDATE issues SET fetched_at = 0", Scope::ISSUES);
        pass(cx, handle, time);
        cx.update_window(handle, |_, window, _| window.activate_window()).unwrap();
        pass(cx, handle, SETTLE);
    };
    cx.update_window(handle, |_, window, _| window.activate_window()).unwrap();
    away(cx, AWAY - Duration::from_secs(1));
    assert_eq!(hub.asked().len(), 1);
    away(cx, AWAY);
    wait_for(cx, "the second request", |_| hub.asked().len() == 2);
}

#[gpui_kit::test]
fn f5_fetches_the_item_and_every_source(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("SUCCESS");
    let (handle, ws) = open_online(cx, dir.path(), SEED, &hub.server.uri());
    let pane = open_pr(cx, handle, &ws);
    shows(cx, &pane, "a pull request", Some(SETTLE));
    pass(cx, handle, SETTLE);
    shows(cx, &pane, "fetched P1", None);
    let before = hub.passes();
    // Fresh or not.
    press(cx, handle, "f5");
    wait_for(cx, "the second request", |_| hub.asked().len() == 2);
    wait_for(cx, "a pass", |_| hub.passes() > before);
    assert!(query_i64(cx, "SELECT fetched_at FROM issues WHERE id = 1") > 0);
}

/// The engine syncs the repository on screen before the others that are due.
#[gpui_kit::test]
fn the_repository_on_screen_syncs_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new("SUCCESS");
    let seed = format!(
        "{SEED} UPDATE repos SET pinned = 1;
         INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (2,'R2','o','b',0,1);
         INSERT INTO sync_state(key, last_synced_at) VALUES ('repo:1', 4102444800), ('repo:2', 4102444800);"
    );
    let (handle, ws) = open_online(cx, dir.path(), &seed, &hub.server.uri());
    open_view(cx, handle, &ws, ViewRef::Repo { repo_id: 2 });
    pass(cx, handle, Duration::ZERO);
    write(cx, "UPDATE sync_state SET last_synced_at = 1 WHERE key IN ('repo:1', 'repo:2')", Scope::SYNC);
    cx.read(|cx| ws.read(cx).store().read(cx).sync().wake());
    let labels = || -> Vec<String> {
        let requests = hub.rt.block_on(hub.server.received_requests()).unwrap();
        requests.iter().filter_map(|r| r.url.path().strip_suffix("/labels").map(str::to_owned)).collect()
    };
    wait_for(cx, "both repositories", |_| labels().len() == 2);
    assert_eq!(labels(), ["/repos/o/b", "/repos/o/a"]);
}
