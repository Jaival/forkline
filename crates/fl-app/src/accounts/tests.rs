use fl_db::queries::layout;
use fl_sync::Identity;
use gpui_kit::{AnyWindowHandle, Entity, TestAppContext};

use super::*;
use crate::test_support::{open_seeded, shown_workspace, wait_for};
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
    let errors = |cx: &mut TestAppContext| cx.read(|cx| ws.read(cx).footer().read(cx).errors_for_test());
    // No token: signed out.
    let both = "bob: Signed out. Sign in as bob again. 1 change did not reach GitHub.";
    wait_for(cx, "the footer names bob", |cx| errors(cx).iter().any(|e| e.as_ref() == both));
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
