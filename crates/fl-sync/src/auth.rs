//! Token lookup (env, OS credential store, GitHub CLI) and the OAuth device
//! flow. Which of the tokens found here may be used is the engine's decision:
//! it asks GitHub who each one belongs to (`Engine::verified_token`).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use fl_types::{AuthPoll, DeviceCode};

use crate::github::Github;
use crate::sync::Viewer;
use crate::{Error, Result};

/// Build-time OAuth app client ID. `None` until the app is registered.
pub const CLIENT_ID: Option<&str> = option_env!("FORKLINE_GITHUB_CLIENT_ID");
/// Dev override, read at run time.
pub const ENV_TOKEN: &str = "FORKLINE_GITHUB_TOKEN";
/// Scopes: private repos, org membership (team review requests), inbox.
pub const SCOPES: &str = "repo read:org notifications";

const SERVICE: &str = "dev.forkline.app";
/// Credential entry of builds that kept one token for all users.
pub const SHARED_ENTRY: &str = "github";

/// Credential entry of the GitHub user `id`.
pub fn user_entry(id: i64) -> String {
    format!("github:{id}")
}

/// Where tokens are kept. The app uses [`System`], tests use [`Memory`].
/// The calls block (a keyring read, a `gh` process). Never log a result.
pub trait Tokens: Send + Sync {
    /// `FORKLINE_GITHUB_TOKEN` (dev). It replaces every other source.
    fn env(&self) -> Option<String>;
    /// Token saved under `entry`. Store errors read as "no token".
    fn stored(&self, entry: &str) -> Option<String>;
    fn store(&self, entry: &str, token: &str) -> Result<()>;
    fn delete(&self, entry: &str) -> Result<()>;
    /// The GitHub CLI's token for `login`; `None`: for its active account.
    fn gh(&self, login: Option<&str>) -> Option<String>;
}

/// The environment, Windows Credential Manager and the GitHub CLI.
#[derive(Default)]
pub struct System {
    /// `gh` runs once per login and process.
    gh: Mutex<HashMap<Option<String>, Option<String>>>,
}

impl Tokens for System {
    fn env(&self) -> Option<String> {
        std::env::var(ENV_TOKEN).ok().filter(|t| !t.is_empty())
    }

    fn stored(&self, name: &str) -> Option<String> {
        entry(name).ok()?.get_password().ok().filter(|t| !t.is_empty())
    }

    fn store(&self, name: &str, token: &str) -> Result<()> {
        entry(name)?.set_password(token).map_err(store_err)
    }

    fn delete(&self, name: &str) -> Result<()> {
        match entry(name)?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(e) => Err(store_err(e)),
        }
    }

    fn gh(&self, login: Option<&str>) -> Option<String> {
        lock(&self.gh).entry(login.map(str::to_owned)).or_insert_with(|| run_gh(login)).clone()
    }
}

/// `gh auth token`, for `login` or the CLI's active account.
fn run_gh(login: Option<&str>) -> Option<String> {
    let mut cmd = std::process::Command::new("gh");
    cmd.args(["auth", "token", "--hostname", "github.com"]);
    if let Some(login) = login {
        cmd.arg(format!("--user={login}"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok().filter(|o| o.status.success())?;
    let token = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    (!token.is_empty()).then_some(token)
}

/// Tokens in memory, for tests.
#[derive(Default)]
pub struct Memory {
    pub env: Option<String>,
    pub stored: Mutex<HashMap<String, String>>,
    /// By login; the key `None` is the CLI's active account.
    pub gh: HashMap<Option<String>, String>,
}

impl Tokens for Memory {
    fn env(&self) -> Option<String> {
        self.env.clone()
    }

    fn stored(&self, entry: &str) -> Option<String> {
        lock(&self.stored).get(entry).cloned()
    }

    fn store(&self, entry: &str, token: &str) -> Result<()> {
        lock(&self.stored).insert(entry.to_owned(), token.to_owned());
        Ok(())
    }

    fn delete(&self, entry: &str) -> Result<()> {
        lock(&self.stored).remove(entry);
        Ok(())
    }

    fn gh(&self, login: Option<&str>) -> Option<String> {
        self.gh.get(&login.map(str::to_owned)).cloned()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One place to look for a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Env,
    Stored(String),
    Gh(Option<String>),
}

/// Where to look for the token of `owner` (the database's user; `None` while
/// it has none), best first. A signed-out database uses only the env token.
pub fn sources(tokens: &dyn Tokens, owner: Option<&Viewer>, signed_out: bool) -> Vec<Source> {
    if tokens.env().is_some() {
        return vec![Source::Env];
    }
    if signed_out {
        return Vec::new();
    }
    let shared = Source::Stored(SHARED_ENTRY.to_owned());
    match owner {
        Some(o) => vec![Source::Stored(user_entry(o.id)), shared, Source::Gh(Some(o.login.clone())), Source::Gh(None)],
        None => vec![shared, Source::Gh(None)],
    }
}

pub fn lookup(tokens: &dyn Tokens, source: &Source) -> Option<String> {
    match source {
        Source::Env => tokens.env(),
        Source::Stored(entry) => tokens.stored(entry),
        Source::Gh(login) => tokens.gh(login.as_deref()),
    }
}

fn entry(user: &str) -> Result<keyring_core::Entry> {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        #[cfg(windows)]
        if let Ok(store) = windows_native_keyring_store::Store::new() {
            keyring_core::set_default_store(store);
        }
    });
    keyring_core::Entry::new(SERVICE, user).map_err(store_err)
}

fn store_err(e: keyring_core::Error) -> Error {
    Error::Invalid(format!("credential store: {e}"))
}

/// A started device flow. `device_code` never leaves Rust.
#[derive(Debug, Clone)]
pub struct Device {
    pub device_code: String,
    pub interval: u32,
    pub expires_at: i64,
}

/// Step 1: ask GitHub for a user code.
pub async fn start(gh: &Github, client_id: &str) -> Result<(DeviceCode, Device)> {
    let v = gh
        .oauth("/login/device/code", &[("client_id", client_id), ("scope", SCOPES)])
        .await?;
    let s = |k: &str| v[k].as_str().map(str::to_owned);
    let n = |k: &str| v[k].as_u64().map(|n| n as u32);
    let (Some(device_code), Some(user_code), Some(verification_uri), Some(expires_in)) =
        (s("device_code"), s("user_code"), s("verification_uri"), n("expires_in"))
    else {
        let msg = v["error_description"].as_str().unwrap_or("unexpected device code response");
        return Err(Error::Api { status: 400, message: msg.to_owned() });
    };
    let interval = n("interval").unwrap_or(5);
    let code = DeviceCode { user_code, verification_uri, expires_in, interval };
    let device = Device { device_code, interval, expires_at: crate::now() + i64::from(expires_in) };
    Ok((code, device))
}

/// Step 2: one poll. On `Done` the token is returned with the poll result.
pub async fn poll(gh: &Github, client_id: &str, device: &mut Device) -> Result<(AuthPoll, Option<String>)> {
    if crate::now() >= device.expires_at {
        return Ok((AuthPoll::Expired, None));
    }
    let v = gh
        .oauth(
            "/login/oauth/access_token",
            &[
                ("client_id", client_id),
                ("device_code", &device.device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ],
        )
        .await?;
    if let Some(token) = v["access_token"].as_str().filter(|t| !t.is_empty()) {
        // The login is filled in by the caller after it reads `/user`.
        return Ok((AuthPoll::Done { login: String::new() }, Some(token.to_owned())));
    }
    let poll = match v["error"].as_str().unwrap_or("") {
        "authorization_pending" => AuthPoll::Pending { interval: device.interval },
        "slow_down" => {
            device.interval = v["interval"].as_u64().map_or(device.interval + 5, |n| n as u32);
            AuthPoll::Pending { interval: device.interval }
        }
        "expired_token" => AuthPoll::Expired,
        "access_denied" => AuthPoll::Denied,
        other => {
            let msg = v["error_description"].as_str().unwrap_or(other);
            return Err(Error::Api { status: 400, message: msg.to_owned() });
        }
    };
    Ok((poll, None))
}
