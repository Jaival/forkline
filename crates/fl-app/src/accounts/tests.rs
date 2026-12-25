use fl_db::queries::layout;
use fl_sync::Identity;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, Entity, TestAppContext};

use super::*;
use crate::test_support::{label, open_seeded, shown_workspace, wait_for};
use crate::workspace::Workspace;

const ME: &str = "INSERT INTO settings(key, value_json) VALUES ('viewer', '{\"id\":10,\"login\":\"me\"}');";

/// A data directory whose database already has `sql` when the app opens.
fn seeded(sql: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fl_db::Db::open(&fl_db::db_path(dir.path())).unwrap().write(|c| c.execute_batch(sql)).unwrap();
    dir
}

fn setting(cx: &mut TestAppContext, store: &Entity<Store>, key: &'static str) -> Option<String> {
    cx.read(|cx| store.read(cx).db().read(|c| layout::setting(c, key)).unwrap())
}

fn viewer(cx: &mut TestAppContext, store: &Entity<Store>) -> Option<i64> {
    cx.read(|cx| store.read(cx).db().read(fl_sync::sync::viewer).unwrap()).map(|v| v.id)
}

fn sign_in(cx: &mut TestAppContext, id: i64, login: &str) -> Option<Entity<Store>> {
    let task = cx.update(|cx| Accounts::sign_in(Identity::unchecked(id, login, &format!("{login}-token")), cx));
    let done = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = done.clone();
    cx.spawn(async move |_| *out.borrow_mut() = Some(task.await.unwrap())).detach();
    wait_for(cx, "sign-in stored", |_| done.borrow().is_some());
    done.take().unwrap()
}

fn switch(cx: &mut TestAppContext, handle: AnyWindowHandle, to: &Entity<Store>) -> Entity<Workspace> {
    let ws = shown_workspace(cx, handle);
    cx.update_window(handle, |_, window, cx| ws.update(cx, |ws, cx| ws.switch_to(to.clone(), window, cx))).unwrap();
    cx.run_until_parked();
    shown_workspace(cx, handle)
}

#[test]
fn the_file_round_trips_and_rejects_other_folders() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(File::load(dir.path()).unwrap(), None);
    let file = File {
        version: 1,
        active: 20,
        accounts: vec![
            Entry { id: 10, login: "me".into(), dir: ROOT.into(), signed_out: false },
            Entry { id: 20, login: "bob".into(), dir: "accounts/20".into(), signed_out: true },
        ],
    };
    file.save(dir.path()).unwrap();
    assert_eq!(File::load(dir.path()).unwrap(), Some(file.clone()));
    assert!(!dir.path().join("accounts.json.tmp").exists());

    let mut bad = file;
    bad.accounts[1].dir = "../elsewhere".into();
    bad.save(dir.path()).unwrap();
    assert!(File::load(dir.path()).is_err());
}

/// A data directory from before accounts opens as it was: its database, its
/// user, its layout and pins. Nothing is written until an account changes.
#[gpui_kit::test]
fn a_data_dir_from_before_accounts_opens_as_before(cx: &mut TestAppContext) {
    let pinned = "INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1);";
    let dir = seeded(&format!("{ME} {pinned}"));
    let (_, ws) = open_seeded(cx, dir.path(), "");
    let store = cx.read(|cx| ws.read(cx).store().clone());
    assert_eq!(viewer(cx, &store), Some(10));
    let pins: i64 = cx.read(|cx| store.read(cx).db().read(|c| c.query_row("SELECT count(*) FROM repos WHERE pinned = 1", [], |r| r.get(0))).unwrap());
    assert_eq!(pins, 1);
    let file = cx.read(|cx| cx.global::<Accounts>().file.clone());
    assert_eq!(file.active, 10);
    assert_eq!(file.accounts, [Entry { id: 10, login: "me".into(), dir: ROOT.into(), signed_out: false }]);
    assert!(!dir.path().join(FILE).exists());
    assert!(dir.path().join("forkline.db").exists());
}

/// The first sign-in of a database without a user claims it, in place.
#[gpui_kit::test]
fn the_first_user_claims_the_root_account(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    assert_eq!(sign_in(cx, 10, "me"), None, "no switch");
    let store = cx.read(|cx| ws.read(cx).store().clone());
    assert_eq!(viewer(cx, &store), Some(10));
    let file = File::load(dir.path()).unwrap().unwrap();
    assert_eq!((file.active, file.accounts.len(), file.accounts[0].dir.as_str()), (10, 1, ROOT));
}

#[gpui_kit::test]
fn a_second_user_gets_an_own_account_and_the_window_switches(cx: &mut TestAppContext) {
    let dir = seeded(ME);
    let (handle, first) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    let root = cx.read(|cx| first.read(cx).store().clone());

    let bob = sign_in(cx, 20, "bob").expect("another account");
    assert_eq!(viewer(cx, &bob), Some(20));
    assert!(dir.path().join("accounts/20/forkline.db").exists());
    assert_eq!(viewer(cx, &root), Some(10), "the first account keeps its user");
    let ids = |f: &File| f.accounts.iter().map(|a| (a.id, a.dir.clone())).collect::<Vec<_>>();
    let file = File::load(dir.path()).unwrap().unwrap();
    assert_eq!(ids(&file), [(10, ROOT.to_owned()), (20, "accounts/20".to_owned())]);

    let shown = switch(cx, handle, &bob);
    assert_eq!(cx.read(|cx| shown.read(cx).store().clone()), bob);
    assert_eq!(cx.read(Accounts::active), bob);
    assert_eq!(File::load(dir.path()).unwrap().unwrap().active, 20);

    // Signing in as bob again uses his account; as me, the first one.
    assert_eq!(sign_in(cx, 20, "bob"), None);
    assert_eq!(sign_in(cx, 10, "me"), Some(root.clone()));
    switch(cx, handle, &root);
    assert_eq!(File::load(dir.path()).unwrap().unwrap().active, 10);
}

/// Look is shared (D5): a switch copies it, deleted keys included.
#[gpui_kit::test]
fn shared_settings_follow_a_switch(cx: &mut TestAppContext) {
    let look = "INSERT INTO settings(key, value_json) VALUES ('theme', '\"light\"'), ('font_size', '15');";
    let dir = seeded(&format!("{ME} {look}"));
    let (handle, first) = open_seeded(cx, dir.path(), "");
    let root = cx.read(|cx| first.read(cx).store().clone());
    let bob = sign_in(cx, 20, "bob").unwrap();
    cx.read(|cx| {
        bob.read(cx).db().write(|c| {
            c.execute_batch(
                "INSERT INTO settings(key, value_json) VALUES ('sidebar', '\"closed\"'), ('theme', '\"dark\"'),
                   ('gpui_layout', '\"bob layout\"');",
            )
        })
    })
    .unwrap();

    switch(cx, handle, &bob);
    assert_eq!(setting(cx, &bob, "theme").as_deref(), Some("\"light\""));
    assert_eq!(setting(cx, &bob, "font_size").as_deref(), Some("15"));
    assert_eq!(setting(cx, &bob, "sidebar"), None, "deleted: the first account's sidebar is open");
    assert_eq!(setting(cx, &bob, "open_home").as_deref(), Some("false"));
    assert_ne!(setting(cx, &bob, "viewer"), setting(cx, &root, "viewer"), "work is per account");
}

/// A signed-out database from before accounts is listed as signed out.
#[gpui_kit::test]
fn an_upgrade_keeps_a_sign_out(cx: &mut TestAppContext) {
    let dir = seeded(&format!("{ME} INSERT INTO settings(key, value_json) VALUES ('signed_out', 'true');"));
    open_seeded(cx, dir.path(), "");
    let file = cx.read(|cx| cx.global::<Accounts>().file.clone());
    assert!(file.accounts[0].signed_out);
}

/// A token claims the root database after launch (as `gh` does), then a
/// second user signs in: both are listed, the first in the root folder.
#[gpui_kit::test]
fn a_root_claimed_after_launch_stays_listed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    let root = cx.read(|cx| ws.read(cx).store().clone());
    cx.read(|cx| root.read(cx).db().write(|c| c.execute_batch(ME))).unwrap();

    sign_in(cx, 20, "bob").expect("another account");
    let file = File::load(dir.path()).unwrap().unwrap();
    let ids = file.accounts.iter().map(|a| (a.id, a.dir.as_str())).collect::<Vec<_>>();
    assert_eq!(ids, [(10, ROOT), (20, "accounts/20")]);
    assert_eq!(file.active, 10);
    // Me again: the root account, not a new folder.
    assert_eq!(sign_in(cx, 10, "me"), None);
    assert!(!dir.path().join("accounts/10").exists());
}

// ---- background accounts (step 4) --------------------------------------------

const BOB: &str = "INSERT INTO settings(key, value_json) VALUES ('viewer', '{\"id\":20,\"login\":\"bob\"}');";

/// A data directory with `me` in the root and `bob` in `accounts/20`, each
/// database seeded with its viewer and `sql`, and `me` active.
fn two_accounts(me: &str, bob: &str) -> tempfile::TempDir {
    let dir = seeded(&format!("{ME} {me}"));
    let bob_dir = dir.path().join("accounts/20");
    std::fs::create_dir_all(&bob_dir).unwrap();
    fl_db::Db::open(&fl_db::db_path(&bob_dir)).unwrap().write(|c| c.execute_batch(&format!("{BOB} {bob}"))).unwrap();
    File {
        version: 1,
        active: 10,
        accounts: vec![
            Entry { id: 10, login: "me".into(), dir: ROOT.into(), signed_out: false },
            Entry { id: 20, login: "bob".into(), dir: "accounts/20".into(), signed_out: false },
        ],
    }
    .save(dir.path())
    .unwrap();
    dir
}

fn open_count(cx: &mut TestAppContext) -> usize {
    cx.read(|cx| cx.global::<Accounts>().open.len())
}

fn open_bob(cx: &mut TestAppContext) -> Entity<Store> {
    cx.update(Accounts::open_background);
    wait_for(cx, "bob's account opens", |cx| open_count(cx) == 2);
    cx.read(|cx| cx.global::<Accounts>().open[1].1.clone())
}

#[gpui_kit::test]
fn only_signed_in_accounts_open_in_the_background(cx: &mut TestAppContext) {
    let dir = two_accounts("", "");
    let mut file = File::load(dir.path()).unwrap().unwrap();
    file.accounts[1].signed_out = true;
    file.save(dir.path()).unwrap();
    open_seeded(cx, dir.path(), "");
    cx.update(Accounts::open_background);
    cx.run_until_parked();
    std::thread::sleep(std::time::Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(open_count(cx), 1);
}

/// An inactive account's change reloads only its own views (there are none).
#[gpui_kit::test]
fn an_inactive_accounts_change_does_not_reload_the_active_views(cx: &mut TestAppContext) {
    let dir = two_accounts("", "");
    let (_, ws) = open_seeded(cx, dir.path(), "");
    let bob = open_bob(cx);
    let me = cx.read(|cx| ws.read(cx).store().clone());
    cx.read(|cx| {
        me.read(cx).db().write(|c| {
            c.execute_batch(
                "INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1,'R','o','a',0);
                 INSERT INTO notifications(id,repo_id,subject_type,title,reason,unread,done,updated_at)
                   VALUES ('1',1,'Issue','t','mention',1,0,1);",
            )
        })
    })
    .unwrap();
    cx.update(|cx| Store::emit_changed(&bob, fl_types::Scope::INBOX, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| ws.read(cx).inbox_unread()), 0, "bob's change is not mine");
    cx.update(|cx| Store::emit_changed(&me, fl_types::Scope::INBOX, cx));
    wait_for(cx, "my change reloads", |cx| cx.read(|cx| ws.read(cx).inbox_unread()) == 1);
}

/// The footer names an inactive account whose actions failed, and shows
/// its notices with its login.
#[gpui_kit::test]
fn the_footer_names_an_inactive_account(cx: &mut TestAppContext) {
    let failed = "INSERT INTO action_queue(kind,payload_json,target_table,target_id,state,next_attempt_at,last_error,created_at)
                  VALUES ('set_state','{}','issues',1,'failed',0,'boom',0);";
    let dir = two_accounts("", failed);
    let (_, ws) = open_seeded(cx, dir.path(), "");
    let bob = open_bob(cx);
    let errors = |cx: &mut TestAppContext| cx.read(|cx| ws.read(cx).sync_watch().read(cx).errors_for_test());
    // No token: signed out.
    let both = "bob: Signed out. Sign in as bob again. 1 change did not reach GitHub.";
    wait_for(cx, "the footer names bob", |cx| errors(cx).iter().any(|e| e.as_ref() == both));
    assert_eq!(cx.read(|cx| ws.read(cx).sync_watch().read(cx).state(cx).line()), "bob needs you");
    cx.update(|cx| {
        bob.read(cx).sync().set_test_token(Some("bob-token"));
        Store::emit_changed(&bob, fl_types::Scope::SYNC, cx);
    });
    wait_for(cx, "bob is signed in", |cx| errors(cx).iter().any(|e| e.as_ref() == "bob: 1 change did not reach GitHub."));
    cx.update(|cx| Store::notice(&bob, "Done all failed.", cx));
    wait_for(cx, "bob's notice", |cx| errors(cx).iter().any(|e| e.as_ref() == "bob: Done all failed."));

    // Signed out on purpose: no longer a problem to name.
    cx.update(|cx| Accounts::set_signed_out(&bob, true, cx)).unwrap();
    wait_for(cx, "bob is dropped", |cx| !errors(cx).iter().any(|e| e.contains("did not reach")));
}

/// Launch with an action queued on the inactive account: its engine starts
/// in the background and sends it with bob's token.
#[gpui_kit::test]
fn an_inactive_accounts_queued_action_is_sent_at_launch(cx: &mut TestAppContext) {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .and(header("authorization", "Bearer bob-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": 20, "login": "bob" })))
            .mount(&server)
            .await;
        Mock::given(method("PATCH"))
            .and(path("/repos/o/r/issues/1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
            .mount(&server)
            .await;
        server
    });
    let item = "INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1,'R','o','r',0);
                INSERT INTO issues(id,node_id,repo_id,number,is_pr,state,title,created_at,updated_at)
                  VALUES (1,'I',1,1,0,'open','an issue',0,0);";
    let dir = two_accounts("", item);
    let tokens = std::sync::Arc::new(fl_sync::auth::Memory::default());
    fl_sync::auth::Tokens::store(&*tokens, "github:20", "bob-token").unwrap();
    let mut config = fl_sync::Config::test(&server.uri());
    config.tokens = tokens;
    // Queued in an earlier session.
    let bob_db = std::sync::Arc::new(fl_db::Db::open(&fl_db::db_path(&dir.path().join("accounts/20"))).unwrap());
    let action = fl_types::Action::SetState { issue_id: 1, state: fl_types::IssueState::Closed };
    rt.block_on(fl_sync::Engine::new(bob_db, config.clone()).enqueue(action)).unwrap();

    cx.executor().allow_parking();
    cx.update(|cx| Accounts::init(dir.path(), config, false, false, cx)).unwrap();
    open_bob(cx);
    let sent = |rt: &tokio::runtime::Runtime| {
        let requests = rt.block_on(server.received_requests()).unwrap();
        requests.iter().filter(|r| r.method.as_str() == "PATCH").map(|r| r.headers["authorization"].to_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    wait_for(cx, "bob's action is sent", |_| !sent(&rt).is_empty());
    assert_eq!(sent(&rt), ["Bearer bob-token"]);
}

// ---- account menu, palette and sign-out switch (step 5) ----------------------

fn shown_store(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Entity<Store> {
    let ws = shown_workspace(cx, handle);
    cx.read(|cx| ws.read(cx).store().clone())
}

fn open_bob_signed_in(cx: &mut TestAppContext, handle: AnyWindowHandle, ws: &Entity<Workspace>) -> Entity<Store> {
    let bob = open_bob(cx);
    cx.update(|cx| {
        bob.read(cx).sync().set_test_token(Some("bob-token"));
        Store::emit_changed(&bob, fl_types::Scope::SYNC, cx);
    });
    wait_for(cx, "auth and background ready", |cx| {
        cx.read(|cx| {
            let f = ws.read(cx).sync_watch().read(cx);
            f.auth().is_some() && f.errors_for_test().is_empty()
        })
    });
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    bob
}

fn unread_sql(ids: &[&str]) -> String {
    let mut sql = String::from("INSERT INTO repos(id, node_id, owner, name, updated_at) VALUES (1,'R','o','a',0);");
    for id in ids {
        sql.push_str(&format!(
            "INSERT INTO notifications(id,repo_id,subject_type,title,reason,unread,done,updated_at) \
             VALUES ('{id}',1,'Issue','t','mention',1,0,1);"
        ));
    }
    sql
}

#[gpui_kit::test]
fn account_list_reports_active_unread_and_signed_out(cx: &mut TestAppContext) {
    let dir = two_accounts(&unread_sql(&["1", "2"]), &unread_sql(&["3"]));
    let (_, ws) = open_seeded(cx, dir.path(), "");
    let bob = open_bob(cx);
    let me = cx.read(|cx| ws.read(cx).store().clone());

    let items = cx.read(|cx| Accounts::list(&me, cx));
    assert_eq!(
        items,
        [
            AccountItem { id: 10, login: "me".into(), active: true, signed_out: false, unread: Some(2) },
            AccountItem { id: 20, login: "bob".into(), active: false, signed_out: false, unread: Some(1) },
        ]
    );

    cx.update(|cx| Accounts::set_signed_out(&bob, true, cx)).unwrap();
    let items = cx.read(|cx| Accounts::list(&me, cx));
    assert!(items[1].signed_out);
    assert_eq!(items[1].unread, None);
}

#[gpui_kit::test]
fn the_account_menu_in_sidebar_and_rail_switches_and_adds_accounts(cx: &mut TestAppContext) {
    let dir = two_accounts(&unread_sql(&["1", "2"]), &unread_sql(&["3"]));
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    let me = cx.read(|cx| ws.read(cx).store().clone());
    let bob = open_bob_signed_in(cx, handle, &ws);

    // Sidebar account menu: me is checked, bob is not; Add account… and Sign out exist.
    crate::test_support::click(cx, handle, "nav-account");
    cx.update_window(handle, |_, window, cx| {
        let mut menu = window.within("popup-menu");
        assert_eq!(menu.find(0usize).checked(), Some(true), "active account checked");
        assert_eq!(menu.find(1usize).checked(), None, "inactive account unchecked");
        assert!(menu.try_find_by_label("Add account…").is_some());
        assert!(menu.try_find_by_label("Sign out").is_some());
        assert!(menu.try_find_by_label("Remove account…").is_none(), "an offline run removes nothing");
        menu.click(1usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let ws = shown_workspace(cx, handle);
    assert_eq!(cx.read(|cx| ws.read(cx).store().clone()), bob, "switched to bob from sidebar");
    wait_for(cx, "bob auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));

    // Collapse to icon rail and switch back to me from the rail's account menu.
    crate::test_support::press(cx, handle, "ctrl-b");
    assert!(!cx.read(|cx| ws.read(cx).sidebar_open()));
    crate::test_support::click(cx, handle, "nav-account");
    cx.update_window(handle, |_, window, cx| {
        let mut menu = window.within("popup-menu");
        assert_eq!(menu.find(0usize).checked(), None);
        assert_eq!(menu.find(1usize).checked(), Some(true), "bob checked in rail menu");
        menu.click(0usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let ws = shown_workspace(cx, handle);
    assert_eq!(cx.read(|cx| ws.read(cx).store().clone()), me, "switched back to me from rail");
    wait_for(cx, "me auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));

    // "Add account…" opens the sign-in dialog; Cancel closes it and restores focus.
    crate::test_support::click(cx, handle, "nav-account");
    cx.update_window(handle, |_, window, cx| {
        window.within("popup-menu").click(3usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.read(|cx| ws.read(cx).sign_in().is_some()), "Add account opened dialog");

    crate::test_support::click(cx, handle, "signin-close");
    assert!(cx.read(|cx| ws.read(cx).sign_in().is_none()), "Cancel closed dialog");
    assert_eq!(shown_store(cx, handle), me);
    let focused = cx.update_window(handle, |_, window, cx| window.focused(cx).is_some()).unwrap();
    assert!(focused, "focus returned to the active view after Cancel");
}

#[gpui_kit::test]
fn add_account_cancel_while_checking_token_stores_nothing(cx: &mut TestAppContext) {
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/user"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "id": 30, "login": "cara" }))
                    .set_delay(Duration::from_millis(300)),
            )
            .mount(&server)
            .await;
        server
    });
    let dir = seeded(ME);
    let (handle, ws) = crate::test_support::open_with(cx, dir.path(), "", &server.uri(), Some("me-token"));
    cx.update(Accounts::persist);
    wait_for(cx, "auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));
    cx.update(|cx| cx.set_reduce_motion(false));

    // Open "Add account…" from the account menu (items: 0=me, 1=sep, 2=Add account…, 3=Sign out).
    crate::test_support::click(cx, handle, "nav-account");
    cx.update_window(handle, |_, window, cx| {
        window.within("popup-menu").click(2usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(cx.read(|cx| ws.read(cx).sign_in().is_some()));

    crate::test_support::type_text(cx, handle, "ghp_cara");
    crate::test_support::press(cx, handle, "enter");
    crate::test_support::click(cx, handle, "signin-close");
    assert!(cx.read(|cx| ws.read(cx).sign_in().is_none()));

    let wait = std::time::Instant::now();
    wait_for(cx, "GitHub answered", |_| wait.elapsed() > Duration::from_millis(600));
    assert_eq!(cx.read(Accounts::known), 1, "cancelled add-account added nobody");
    assert!(!dir.path().join("accounts/30").exists());
}

#[gpui_kit::test]
fn signing_out_switches_to_another_signed_in_account(cx: &mut TestAppContext) {
    let dir = two_accounts("", "");
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    let bob = open_bob_signed_in(cx, handle, &ws);

    // Sign out of me via the account menu (item 4): switches to bob.
    crate::test_support::click(cx, handle, "nav-account");
    cx.update_window(handle, |_, window, cx| {
        window.within("popup-menu").click(4usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    wait_for(cx, "switched to bob", |cx| shown_store(cx, handle) == bob);

    let ws_bob = shown_workspace(cx, handle);
    wait_for(cx, "bob auth read", |cx| cx.read(|cx| ws_bob.read(cx).sync_watch().read(cx).auth().is_some()));
    cx.update_window(handle, |_, window, cx| window.render_frame(cx)).unwrap();
    assert!(cx.read(|cx| ws_bob.read(cx).sign_in().is_none()), "no sign-in dialog on bob");
    let file = File::load(dir.path()).unwrap().unwrap();
    assert_eq!(file.active, 20);
    assert!(file.entry(10).unwrap().signed_out);
    assert!(!file.entry(20).unwrap().signed_out);

    // Sign out of bob (last signed-in account): stays on bob and opens sign-in.
    crate::test_support::click(cx, handle, "nav-account");
    cx.update_window(handle, |_, window, cx| {
        window.within("popup-menu").click(4usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    wait_for(cx, "sign-in dialog opens on bob", |cx| cx.read(|cx| ws_bob.read(cx).sign_in().is_some()));
    assert_eq!(shown_store(cx, handle), bob);
    let file = File::load(dir.path()).unwrap().unwrap();
    assert!(file.entry(20).unwrap().signed_out);
}

#[gpui_kit::test]
fn the_palette_switches_accounts_adds_and_signs_out(cx: &mut TestAppContext) {
    let dir = two_accounts(&unread_sql(&["1"]), &unread_sql(&["2", "3"]));
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    let me = cx.read(|cx| ws.read(cx).store().clone());
    let bob = open_bob_signed_in(cx, handle, &ws);

    let palette_labels = |cx: &mut TestAppContext, ws: &Entity<Workspace>| {
        cx.read(|cx| ws.read(cx).palette().map(|p| p.read(cx).labels(cx)).unwrap_or_default())
    };
    crate::test_support::press(cx, handle, "ctrl-k");
    let l = palette_labels(cx, &ws);
    assert!(l.iter().any(|x| x == "Switch to bob"), "{l:?}");
    assert!(!l.iter().any(|x| x == "Switch to me"), "{l:?}");
    assert!(l.iter().any(|x| x == "Add account…"), "{l:?}");
    assert!(l.iter().any(|x| x == "Sign out"), "{l:?}");

    crate::test_support::type_text(cx, handle, "switch to bob");
    crate::test_support::press(cx, handle, "enter");
    wait_for(cx, "switched to bob", |cx| shown_store(cx, handle) == bob);

    let ws_bob = shown_workspace(cx, handle);
    wait_for(cx, "bob auth read", |cx| cx.read(|cx| ws_bob.read(cx).sync_watch().read(cx).auth().is_some()));
    crate::test_support::press(cx, handle, "ctrl-k");
    let l = palette_labels(cx, &ws_bob);
    assert!(l.iter().any(|x| x == "Switch to me"), "{l:?}");
    assert!(!l.iter().any(|x| x == "Switch to bob"), "{l:?}");

    // "Add account…" from palette opens dialog; Esc cancels.
    crate::test_support::type_text(cx, handle, "add account");
    crate::test_support::press(cx, handle, "enter");
    assert!(cx.read(|cx| ws_bob.read(cx).sign_in().is_some()));
    crate::test_support::press(cx, handle, "escape");
    assert!(cx.read(|cx| ws_bob.read(cx).sign_in().is_none()));
    assert_eq!(shown_store(cx, handle), bob);

    // "Sign out" from palette switches back to me.
    crate::test_support::press(cx, handle, "ctrl-k");
    crate::test_support::type_text(cx, handle, "sign out");
    crate::test_support::press(cx, handle, "enter");
    wait_for(cx, "switched back to me", |cx| shown_store(cx, handle) == me);
}

#[gpui_kit::test]
fn switching_to_a_signed_out_account_opens_it_and_prompts_sign_in(cx: &mut TestAppContext) {
    let dir = two_accounts("", "INSERT INTO settings(key, value_json) VALUES ('signed_out', 'true');");
    let mut file = File::load(dir.path()).unwrap().unwrap();
    file.accounts[1].signed_out = true;
    file.save(dir.path()).unwrap();

    let (handle, ws) = open_seeded(cx, dir.path(), "");
    wait_for(cx, "me auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));
    assert_eq!(open_count(cx), 1, "signed-out bob stays closed");

    crate::test_support::click(cx, handle, "nav-account");
    cx.update_window(handle, |_, window, cx| {
        window.within("popup-menu").click(1usize, cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let ws_bob = shown_workspace(cx, handle);
    assert_eq!(open_count(cx), 2, "bob opened on demand");
    assert_eq!(viewer(cx, &cx.read(|cx| ws_bob.read(cx).store().clone())), Some(20));
    wait_for(cx, "sign-in prompt on signed-out bob", |cx| cx.read(|cx| ws_bob.read(cx).sign_in().is_some()));
}

// ---- remove account (step 6) -------------------------------------------------

fn finish<T: 'static>(cx: &mut TestAppContext, task: Task<T>) -> T {
    let done = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = done.clone();
    cx.spawn(async move |_| *out.borrow_mut() = Some(task.await)).detach();
    wait_for(cx, "task done", |_| done.borrow().is_some());
    done.take().unwrap()
}

/// The root account, open with its engine running, is removed while bob is
/// on screen: its files and token go, the data directory and bob stay.
#[gpui_kit::test]
fn removing_the_root_account_deletes_its_files_and_token_only(cx: &mut TestAppContext) {
    use fl_sync::auth::Tokens as _;

    let dir = two_accounts("", "");
    let mut file = File::load(dir.path()).unwrap().unwrap();
    file.active = 20;
    file.save(dir.path()).unwrap();
    std::fs::create_dir_all(dir.path().join("git/o/r.git")).unwrap();
    std::fs::write(dir.path().join("git/o/r.git/HEAD"), "ref: refs/heads/main").unwrap();
    std::fs::create_dir_all(dir.path().join("accounts/20/git/o/r.git")).unwrap();
    let tokens = std::sync::Arc::new(fl_sync::auth::Memory::default());
    tokens.store("github:10", "me-token").unwrap();
    tokens.store("github:20", "bob-token").unwrap();
    let mut config = fl_sync::Config::test(crate::test_support::NO_GITHUB);
    config.tokens = tokens.clone();

    cx.executor().allow_parking();
    cx.update(|cx| Accounts::init(dir.path(), config, false, false, cx)).unwrap();
    cx.update(Accounts::persist);
    let bob = cx.read(Accounts::active);
    // Online: its sync loop and action worker hold the database.
    let root = cx.update(|cx| Accounts::open_account(10, cx)).unwrap();
    let refused = cx.update(|cx| Accounts::remove(bob.clone(), cx));
    assert!(finish(cx, refused).is_err(), "not the one on screen");

    let task = cx.update(|cx| Accounts::remove(root, cx));
    finish(cx, task).unwrap();
    for name in ["forkline.db", "forkline.db-wal", "forkline.db-shm", "git"] {
        assert!(!dir.path().join(name).exists(), "{name} is gone");
    }
    assert!(dir.path().join("accounts/20/forkline.db").exists());
    assert!(dir.path().join("accounts/20/git/o/r.git").exists());
    assert_eq!(tokens.stored("github:10"), None);
    assert_eq!(tokens.stored("github:20").as_deref(), Some("bob-token"));
    let file = File::load(dir.path()).unwrap().unwrap();
    assert_eq!((file.active, file.accounts.len(), file.accounts[0].id), (20, 1, 20));
    assert_eq!(open_count(cx), 1);
    assert_eq!(viewer(cx, &bob), Some(20));
}

/// "Remove account…" asks first; Remove switches to the other account and
/// deletes the one that was on screen.
#[gpui_kit::test]
fn remove_account_asks_then_switches_and_deletes(cx: &mut TestAppContext) {
    let dir = two_accounts("", "");
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    let me = cx.read(|cx| ws.read(cx).store().clone());
    let bob = open_bob_signed_in(cx, handle, &ws);
    let ws_bob = switch(cx, handle, &bob);
    wait_for(cx, "bob auth read", |cx| cx.read(|cx| ws_bob.read(cx).sync_watch().read(cx).auth().is_some()));

    crate::test_support::press(cx, handle, "ctrl-k");
    let labels = cx.read(|cx| ws_bob.read(cx).palette().map(|p| p.read(cx).labels(cx)).unwrap_or_default());
    assert!(labels.iter().any(|x| x == "Remove account…"), "{labels:?}");
    crate::test_support::press(cx, handle, "escape");

    let remove_from_menu = |cx: &mut TestAppContext| {
        crate::test_support::click(cx, handle, "nav-account");
        cx.update_window(handle, |_, window, cx| {
            // 0 me, 1 bob, 2 separator, 3 Add account…, 4 Sign out, 5 Remove account…
            let mut menu = window.within("popup-menu");
            assert!(menu.try_find_by_label("Remove account…").is_some());
            menu.click(5usize, cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    };
    let window = gpui_kit::VisualTestContext::from_window(handle, cx);
    remove_from_menu(cx);
    assert!(window.has_pending_prompt());
    window.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(shown_store(cx, handle), bob);
    assert!(dir.path().join("accounts/20/forkline.db").exists());

    remove_from_menu(cx);
    window.simulate_prompt_answer("Remove");
    let task = |cx: &mut TestAppContext| label(cx, handle, ("tray-task", 0usize));
    wait_for(cx, "the tray says so", |cx| task(cx).as_deref() == Some("Account removed, bob"));
    cx.executor().advance_clock(crate::sync_watch::FRESH);
    cx.run_until_parked();
    assert_eq!(task(cx), None);
    assert!(!dir.path().join("accounts/20").exists(), "bob's folder is gone");
    assert_eq!(shown_store(cx, handle), me);
    let file = File::load(dir.path()).unwrap().unwrap();
    assert_eq!((file.active, file.accounts.len()), (10, 1));
    assert!(dir.path().join("forkline.db").exists());
    let ws_me = shown_workspace(cx, handle);
    wait_for(cx, "me auth read", |cx| cx.read(|cx| ws_me.read(cx).sync_watch().read(cx).auth().is_some()));
    let errors = cx.read(|cx| ws_me.read(cx).sync_watch().read(cx).errors_for_test());
    assert!(errors.is_empty(), "the removed account is not reported as signed out: {errors:?}");
}

/// Remove the only account from the palette; resolves to the store shown
/// after it.
fn remove_only(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Entity<Store> {
    let old = shown_store(cx, handle);
    let old_ws = shown_workspace(cx, handle);
    let asked = cx.read(|cx| old_ws.read(cx).sign_in().is_some());
    crate::test_support::press(cx, handle, "ctrl-k");
    crate::test_support::type_text(cx, handle, "remove account");
    crate::test_support::press(cx, handle, "enter");
    let window = gpui_kit::VisualTestContext::from_window(handle, cx);
    assert!(window.has_pending_prompt());
    window.simulate_prompt_answer("Remove");
    wait_for(cx, "another account shows", |cx| shown_store(cx, handle) != old);
    assert_eq!(cx.read(|cx| old_ws.read(cx).sign_in().is_some()), asked, "the removed account asks nobody to sign in");
    shown_store(cx, handle)
}

/// A sign-in while the only account goes would list it again.
#[gpui_kit::test]
fn nobody_signs_in_while_the_only_account_is_removed(cx: &mut TestAppContext) {
    let dir = seeded(ME);
    open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    let (removed, refused) = cx.update(|cx| {
        let removed = Accounts::remove(Accounts::active(cx), cx);
        (removed, Accounts::sign_in(Identity::unchecked(10, "me", "me-token"), cx))
    });
    assert!(finish(cx, refused).unwrap_err().to_string().contains("being removed"));
    finish(cx, removed).unwrap();
    assert_eq!(File::load(dir.path()).unwrap(), Some(File { version: 1, active: 0, accounts: vec![] }));
    assert!(!cx.read(Accounts::removing));
}

/// Without its only account the app shows an empty, signed-out one in the
/// data directory with the same look, which the next user to sign in gets.
#[gpui_kit::test]
fn removing_the_only_account_leaves_an_empty_one(cx: &mut TestAppContext) {
    let dir = seeded(&format!(
        "{ME} INSERT INTO settings(key, value_json) VALUES ('theme', '\"light\"'); \
         INSERT INTO repos(id, node_id, owner, name, updated_at, pinned) VALUES (1,'R','o','a',0,1);"
    ));
    std::fs::create_dir_all(dir.path().join("git/o/a.git")).unwrap();
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    wait_for(cx, "auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));

    let empty = remove_only(cx, handle);
    assert_eq!(cx.read(Accounts::active), empty);
    assert_eq!(viewer(cx, &empty), None);
    let pinned = cx.read(|cx| empty.read(cx).db().read(fl_db::queries::repo::pinned).unwrap());
    assert!(pinned.is_empty());
    assert_eq!(setting(cx, &empty, "theme").as_deref(), Some("\"light\""));
    assert!(setting(cx, &empty, fl_sync::engine::SIGNED_OUT).is_some(), "a gh token must not claim it");
    assert!(!dir.path().join("git").exists());
    assert_eq!(File::load(dir.path()).unwrap(), Some(File { version: 1, active: 0, accounts: vec![] }));
    let ws = shown_workspace(cx, handle);
    wait_for(cx, "sign-in dialog", |cx| cx.read(|cx| ws.read(cx).sign_in().is_some()));
    assert!(cx.read(|cx| Accounts::list(&empty, cx)).is_empty(), "nothing left to remove");

    assert_eq!(sign_in(cx, 30, "eve"), None, "the empty account becomes eve's");
    assert_eq!(viewer(cx, &empty), Some(30));
    let file = File::load(dir.path()).unwrap().unwrap();
    assert_eq!((file.active, file.accounts.len(), file.accounts[0].dir.as_str()), (30, 1, ROOT));
}

/// The only account can be a later one, after the root account was removed.
#[gpui_kit::test]
fn removing_an_only_account_outside_the_root_opens_the_root(cx: &mut TestAppContext) {
    let dir = two_accounts("", "");
    let mut file = File::load(dir.path()).unwrap().unwrap();
    file.active = 20;
    file.accounts.remove(0);
    file.save(dir.path()).unwrap();
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(dir.path().join(format!("forkline.db{suffix}")));
    }
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    wait_for(cx, "auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));

    let empty = remove_only(cx, handle);
    assert_eq!(viewer(cx, &empty), None);
    assert!(!dir.path().join("accounts/20").exists());
    assert!(dir.path().join("forkline.db").exists());
    assert_eq!(open_count(cx), 1);
}

/// A database that cannot be deleted keeps its user, who stays listed: the
/// removal can be tried again.
#[cfg(windows)]
#[gpui_kit::test]
fn the_only_account_can_be_removed_again_after_a_failure(cx: &mut TestAppContext) {
    use std::os::windows::fs::OpenOptionsExt as _;

    let dir = seeded(ME);
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    wait_for(cx, "auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));
    // Others may read and write (1 | 2), not delete (4).
    let db = fl_db::db_path(dir.path());
    let held = std::fs::OpenOptions::new().read(true).share_mode(1 | 2).open(db).unwrap();

    let kept = remove_only(cx, handle);
    drop(held);
    assert_eq!(viewer(cx, &kept), Some(10));
    assert_eq!(cx.read(|cx| Accounts::login_of(&kept, cx)).as_deref(), Some("me"));
    let me = Entry { id: 10, login: "me".into(), dir: ROOT.into(), signed_out: true };
    assert_eq!(File::load(dir.path()).unwrap(), Some(File { version: 1, active: 10, accounts: vec![me] }));

    let ws = shown_workspace(cx, handle);
    wait_for(cx, "sign-in dialog", |cx| cx.read(|cx| ws.read(cx).sign_in().is_some()));
    crate::test_support::press(cx, handle, "escape");
    let empty = remove_only(cx, handle);
    assert_eq!(viewer(cx, &empty), None);
    assert_eq!(cx.read(Accounts::known), 0);
}

/// A clone that cannot be deleted: an account still opens, and the failure
/// shows in it.
#[cfg(windows)]
#[gpui_kit::test]
fn a_failed_removal_of_the_only_account_is_reported(cx: &mut TestAppContext) {
    use std::os::windows::fs::OpenOptionsExt as _;

    let dir = seeded(ME);
    std::fs::create_dir_all(dir.path().join("git")).unwrap();
    let locked = dir.path().join("git/locked");
    std::fs::write(&locked, "").unwrap();
    let (handle, ws) = open_seeded(cx, dir.path(), "");
    cx.update(Accounts::persist);
    wait_for(cx, "auth read", |cx| cx.read(|cx| ws.read(cx).sync_watch().read(cx).auth().is_some()));
    let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&locked).unwrap();

    let shown = remove_only(cx, handle);
    drop(held);
    assert_eq!(cx.read(Accounts::active), shown);
    let ws = shown_workspace(cx, handle);
    wait_for(cx, "the failure shows", |cx| {
        cx.read(|cx| ws.read(cx).sync_watch().read(cx).errors_for_test()).iter().any(|e| e.contains("Cannot finish removing"))
    });
}
