//! A token is used only for the user the database belongs to. The seed's
//! viewer is `me` (id 10); `bob` (id 20) is someone else.

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use common::Env;
use fl_sync::auth::{Memory, SHARED_ENTRY, Tokens as _};
use fl_sync::{Config, Engine};
use fl_types::{Action, IssueState};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, ResponseTemplate};

const ME: &str = "github:10";

/// The seeded database and a mock GitHub that knows the tokens `me-token`,
/// `me-new-token` and `bob-token`, and accepts closing issue 1.
async fn env() -> Env {
    let env = common::env().await;
    for (token, id, login) in [("me-token", 10, "me"), ("me-new-token", 10, "me"), ("bob-token", 20, "bob")] {
        Mock::given(method("GET"))
            .and(path("/user"))
            .and(header("authorization", format!("Bearer {token}").as_str()))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": id, "login": login })))
            .mount(&env.server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" })))
        .with_priority(u8::MAX)
        .mount(&env.server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/o/r/issues/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&env.server)
        .await;
    env
}

/// A fresh launch on `env`'s database with these tokens.
fn launch(env: &Env, tokens: &Arc<Memory>) -> Arc<Engine> {
    let mut cfg = Config::test(&env.server.uri());
    cfg.tokens = tokens.clone();
    Engine::new(env.db.clone(), cfg)
}

fn stored(entries: &[(&str, &str)]) -> Arc<Memory> {
    let tokens = Memory::default();
    for (entry, token) in entries {
        tokens.store(entry, token).unwrap();
    }
    Arc::new(tokens)
}

/// `gh` signed in as `login`, its active account.
fn gh(login: &str, token: &str) -> Arc<Memory> {
    let gh = HashMap::from([(None, token.to_owned()), (Some(login.to_owned()), token.to_owned())]);
    Arc::new(Memory { gh, ..Default::default() })
}

fn close() -> Action {
    Action::SetState { issue_id: 1, state: IssueState::Closed }
}

/// The `Authorization` headers of the changes GitHub received.
async fn writes(env: &Env) -> Vec<String> {
    let requests = env.server.received_requests().await.unwrap();
    let writes = requests.iter().filter(|r| r.method.as_str() != "GET");
    writes.map(|r| r.headers["authorization"].to_str().unwrap().to_owned()).collect()
}

/// `gh auth switch`, or another data directory's sign-in, changed the token
/// under a database that still has `me`'s unsent action.
#[tokio::test(flavor = "multi_thread")]
async fn an_action_is_never_sent_as_another_user() {
    let env = env().await;
    for tokens in [gh("bob", "bob-token"), stored(&[(SHARED_ENTRY, "bob-token")])] {
        let engine = launch(&env, &tokens);
        engine.enqueue(close()).await.unwrap();
        assert_eq!(engine.process_actions().await.unwrap(), 0);
        engine.sync_once().await;
        assert_eq!(writes(&env).await, [] as [&str; 0]);
        assert_eq!(env.q::<i64>("SELECT count(*) FROM sync_state"), 0, "no sync either");
        assert!(!engine.auth_state().await.unwrap().signed_in);
        let error = engine.status().await.unwrap().error.unwrap();
        assert!(error.contains("belongs to bob") && error.contains("Sign in as me"), "{error}");
    }

    // The owner's token is back: the action goes out with it.
    let engine = launch(&env, &stored(&[(ME, "me-token")]));
    assert_eq!(engine.process_actions().await.unwrap(), 1);
    assert_eq!(writes(&env).await, ["Bearer me-token"]);
    assert_eq!(env.q::<i64>("SELECT count(*) FROM action_queue"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_as_another_user_is_refused() {
    let env = env().await;
    let tokens = stored(&[(ME, "me-token")]);
    let engine = launch(&env, &tokens);
    engine.enqueue(close()).await.unwrap();
    engine.sign_out().await.unwrap();

    let bob = engine.check_token("bob-token").await.unwrap();
    assert_eq!(bob.viewer.login, "bob");
    let error = engine.sign_in(bob).await.unwrap_err().to_string();
    assert!(error.contains("Sign in as me"), "{error}");
    assert_eq!(tokens.stored("github:20"), None, "nothing is stored");
    assert!(!engine.auth_state().await.unwrap().signed_in);
    assert_eq!(engine.process_actions().await.unwrap(), 0);

    engine.sign_in(engine.check_token("me-token").await.unwrap()).await.unwrap();
    assert_eq!(engine.process_actions().await.unwrap(), 1);
    assert_eq!(writes(&env).await, ["Bearer me-token"]);
}

/// Sign-out must hold although `gh` still has a token, also after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn sign_out_holds_for_gh_users() {
    let env = env().await;
    let tokens = gh("me", "me-token");
    let engine = launch(&env, &tokens);
    assert_eq!(engine.verified_token().await.unwrap().as_deref(), Some("me-token"));
    assert_eq!(engine.auth_state().await.unwrap().login.as_deref(), Some("me"));

    engine.sign_out().await.unwrap();
    for engine in [engine, launch(&env, &tokens)] {
        assert!(!engine.auth_state().await.unwrap().signed_in);
        assert_eq!(engine.verified_token().await.unwrap(), None);
    }
    // A sign-in lifts it, and the next launch keeps it.
    let engine = launch(&env, &tokens);
    engine.sign_in(engine.check_token("me-token").await.unwrap()).await.unwrap();
    assert!(launch(&env, &tokens).auth_state().await.unwrap().signed_in);
}

/// Older builds kept one entry for every user and data directory.
#[tokio::test(flavor = "multi_thread")]
async fn the_shared_entry_moves_to_its_user_only() {
    let env = env().await;
    let tokens = stored(&[(SHARED_ENTRY, "me-token")]);
    assert!(launch(&env, &tokens).verified_token().await.unwrap().is_some());
    assert_eq!(tokens.stored(ME).as_deref(), Some("me-token"));
    assert_eq!(tokens.stored(SHARED_ENTRY), None);

    // Someone else's stays, and does not hide the owner's `gh` token.
    let tokens = gh("me", "me-token");
    tokens.store(SHARED_ENTRY, "bob-token").unwrap();
    let engine = launch(&env, &tokens);
    assert_eq!(engine.verified_token().await.unwrap().as_deref(), Some("me-token"));
    engine.sign_out().await.unwrap();
    assert_eq!(tokens.stored(SHARED_ENTRY).as_deref(), Some("bob-token"));

    // Also when the check found no token of the owner.
    let tokens = stored(&[(SHARED_ENTRY, "bob-token")]);
    env.db.write(|c| c.execute("DELETE FROM settings WHERE key = 'signed_out'", [])).unwrap();
    let engine = launch(&env, &tokens);
    assert_eq!(engine.verified_token().await.unwrap(), None);
    for _ in 0..2 {
        engine.sign_out().await.unwrap();
        assert_eq!(tokens.stored(SHARED_ENTRY).as_deref(), Some("bob-token"));
    }
}

/// Start a sync pass whose first request (`/user/repos`) gets `answer` late,
/// and return once GitHub has that request.
async fn sync_in_flight(env: &Env, engine: &Arc<Engine>, answer: ResponseTemplate) -> tokio::task::JoinHandle<()> {
    Mock::given(method("GET"))
        .and(path("/user/repos"))
        .respond_with(answer.set_delay(Duration::from_secs(1)))
        .mount(&env.server)
        .await;
    let engine = engine.clone();
    let pass = tokio::spawn(async move { engine.sync_once().await });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !paths(env).await.contains(&"/user/repos".to_owned()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    pass
}

async fn paths(env: &Env) -> Vec<String> {
    env.server.received_requests().await.unwrap().iter().map(|r| r.url.path().to_owned()).collect()
}

/// The old token's 401 arrives after the user has signed in again.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_401_keeps_the_new_sign_in() {
    let env = env().await;
    let engine = launch(&env, &stored(&[(ME, "me-token")]));
    let unauthorized = ResponseTemplate::new(401).set_body_json(json!({ "message": "Bad credentials" }));
    let pass = sync_in_flight(&env, &engine, unauthorized).await;
    engine.sign_in(engine.check_token("me-new-token").await.unwrap()).await.unwrap();
    assert!(!pass.is_finished(), "the 401 must come after the sign-in");
    pass.await.unwrap();
    assert_eq!(engine.token().as_deref(), Some("me-new-token"));
    assert!(engine.auth_state().await.unwrap().signed_in);

    // A 401 for the token in use still signs out.
    engine.sync_once().await;
    assert_eq!(engine.token(), None);
    assert!(!engine.auth_state().await.unwrap().signed_in);
}

/// Sign-out ends the running pass after the current stage (the repo list).
#[tokio::test(flavor = "multi_thread")]
async fn sign_out_stops_a_running_sync() {
    let env = env().await;
    // Without this answer the pass would end here with an error.
    Mock::given(method("GET"))
        .and(path("/user/starred"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;
    let engine = launch(&env, &stored(&[(ME, "me-token")]));
    let pass = sync_in_flight(&env, &engine, ResponseTemplate::new(200).set_body_json(json!([]))).await;
    engine.sign_out().await.unwrap();
    assert!(!pass.is_finished(), "the answer must come after the sign-out");
    pass.await.unwrap();
    assert_eq!(paths(&env).await, ["/user", "/user/repos", "/user/starred"]);
}

/// A `gh` user never opens the sign-in dialog: the first token claims a
/// database that has no user.
#[tokio::test(flavor = "multi_thread")]
async fn the_first_token_claims_a_new_database() {
    let env = env().await;
    env.db.write(|c| c.execute("DELETE FROM settings", [])).unwrap();
    let engine = launch(&env, &gh("bob", "bob-token"));
    assert!(engine.verified_token().await.unwrap().is_some());
    assert_eq!(engine.auth_state().await.unwrap().login.as_deref(), Some("bob"));
    assert_eq!(env.q::<String>("SELECT value_json FROM settings WHERE key = 'viewer'"), r#"{"id":20,"login":"bob"}"#);
}

/// Offline: the app looks signed in, sends nothing, and checks again later.
#[tokio::test(flavor = "multi_thread")]
async fn offline_the_check_waits() {
    let env = env().await;
    let mut cfg = Config::test("http://127.0.0.1:9");
    cfg.tokens = stored(&[(ME, "me-token")]);
    let engine = Engine::new(env.db.clone(), cfg);
    engine.enqueue(close()).await.unwrap();
    assert_eq!(engine.process_actions().await.unwrap(), 0);
    assert!(matches!(engine.verified_token().await, Err(fl_sync::Error::Network(_))));
    assert!(engine.auth_state().await.unwrap().signed_in);
    assert_eq!(env.q::<String>("SELECT state FROM action_queue"), "pending");
}

/// One `GET /user` per launch, however many callers ask at once.
#[tokio::test(flavor = "multi_thread")]
async fn the_token_is_checked_once() {
    let env = env().await;
    let engine = launch(&env, &stored(&[(ME, "me-token")]));
    let (a, b) = tokio::join!(engine.verified_token(), engine.verified_token());
    assert!(a.unwrap().is_some() && b.unwrap().is_some());
    engine.verified_token().await.unwrap();
    assert_eq!(env.server.received_requests().await.unwrap().len(), 1);
}
