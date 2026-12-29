//! Whose token this is, sign-in and sign-out.

use fl_db::Db;
use fl_types::{AuthPoll, AuthState, DeviceCode, Scope};
use serde_json::Value;

use super::{Blocked, Engine};
use crate::auth::{self, Source, Tokens};
use crate::github::Api;
use crate::sync::Viewer;
use crate::{Error, Result, read, sync, write};

/// Settings key: the user signed out, so no stored or `gh` token may be used
/// until the next sign-in.
pub const SIGNED_OUT: &str = "signed_out";

/// A token and the GitHub user it belongs to, not stored yet. Give it to
/// [`Engine::sign_in`] of the account whose user it is.
pub struct Identity {
    pub viewer: Viewer,
    /// The raw `/user` response.
    me: Value,
    token: String,
}

impl Identity {
    /// Make `db` (a new account's, before its engine starts) belong to this
    /// user, so no other token can claim it first.
    pub fn claim(&self, db: &Db) -> Result<()> {
        db.write(|c| {
            let tx = c.transaction()?;
            sync::save_viewer(&tx, &self.viewer, &self.me)?;
            tx.commit()
        })?;
        Ok(())
    }

    /// Tests: an identity GitHub was not asked about.
    pub fn unchecked(id: i64, login: &str, token: &str) -> Self {
        let viewer = Viewer { id, login: login.to_owned() };
        Self { me: serde_json::json!({ "id": id, "login": login }), viewer, token: token.to_owned() }
    }
}

impl std::fmt::Debug for Identity {
    // Never print the token.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity").field("viewer", &self.viewer).finish_non_exhaustive()
    }
}

/// One poll of the device flow.
#[derive(Debug)]
pub enum Polled {
    Waiting(AuthPoll),
    /// The user approved.
    Done(Identity),
}

fn wrong_user(token: &Viewer, owner: &Viewer) -> String {
    format!(
        "This GitHub token belongs to {}, but the data here belongs to {}. Sign in as {}.",
        token.login, owner.login, owner.login
    )
}

impl Engine {
    /// The token, if [`Self::verified_token`] has found it already. Never log
    /// the result.
    pub fn token(&self) -> Option<String> {
        self.rt().token.clone()
    }

    /// The token of the user this database belongs to. The first call of a
    /// launch asks GitHub who the token belongs to; every request for this
    /// database must use the result, so that cached data and queued actions
    /// never go out as someone else. A database with no user yet gets the
    /// token's. `None`: the user must sign in. Never log the result.
    pub async fn verified_token(&self) -> Result<Option<String>> {
        let _identity = self.identity.lock().await;
        {
            let rt = self.rt();
            if rt.token.is_some() || rt.blocked.is_some() {
                return Ok(rt.token.clone());
            }
        }
        self.may_ask(&[Api::Rest])?;
        let (owner, sources) = self.sources().await?;
        let mut blocked = None;
        for source in sources {
            let place = source.clone();
            let Some(token) = self.tokens(move |t| auth::lookup(t, &place)).await? else { continue };
            let (viewer, me) = match sync::whoami(&self.gh, &token).await {
                Ok(found) => found,
                Err(Error::Unauthorized) => {
                    blocked = blocked.or(Some(Blocked::Rejected));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if let Some(owner) = owner.as_ref().filter(|o| o.id != viewer.id) {
                blocked = Some(Blocked::WrongUser(wrong_user(&viewer, owner)));
                continue;
            }
            if source == Source::Stored(auth::SHARED_ENTRY.into()) {
                // Its user is known now: move it to that user's own entry.
                let (entry, token) = (auth::user_entry(viewer.id), token.clone());
                self.tokens(move |t| {
                    t.store(&entry, &token)?;
                    t.delete(auth::SHARED_ENTRY)
                })
                .await??;
            }
            self.accept(viewer, me, token.clone()).await?;
            return Ok(Some(token));
        }
        let changed = blocked.is_some();
        self.rt().blocked = blocked;
        if changed {
            // The app re-reads auth state and asks the user to sign in.
            self.emit(Scope::SYNC);
        }
        Ok(None)
    }

    /// Tests: sign in without the device flow or an identity check.
    pub fn set_test_token(&self, token: Option<&str>) {
        let mut rt = self.rt();
        rt.token = token.map(str::to_owned);
        rt.blocked = None;
    }

    /// Run `f` on the token store, off the async runtime.
    async fn tokens<T: Send + 'static>(&self, f: impl FnOnce(&dyn Tokens) -> T + Send + 'static) -> Result<T> {
        let tokens = self.cfg.tokens.clone();
        tokio::task::spawn_blocking(move || f(&*tokens))
            .await
            .map_err(|e| Error::Invalid(format!("token lookup failed: {e}")))
    }

    pub async fn auth_state(&self) -> Result<AuthState> {
        let (owner, sources) = self.sources().await?;
        let known = {
            let rt = self.rt();
            if rt.blocked.is_some() { Some(false) } else { rt.token.is_some().then_some(true) }
        };
        // Before the first check (or offline), a token that exists counts.
        let signed_in = match known {
            Some(known) => known,
            None => self.tokens(move |t| sources.iter().any(|s| auth::lookup(t, s).is_some())).await?,
        };
        Ok(AuthState {
            signed_in,
            login: owner.map(|o| o.login).filter(|_| signed_in),
            client_id_configured: self.cfg.client_id.is_some(),
            env_override: self.cfg.tokens.env().is_some(),
        })
    }

    pub async fn auth_start(&self) -> Result<DeviceCode> {
        let Some(client_id) = &self.cfg.client_id else {
            return Err(Error::Invalid(
                "This build has no GitHub OAuth client ID. Set FORKLINE_GITHUB_TOKEN to a personal access token instead."
                    .into(),
            ));
        };
        let (code, device) = auth::start(&self.gh, client_id).await?;
        self.rt().device = Some(device);
        Ok(code)
    }

    /// One poll of the device flow. Once the user approved, GitHub says whose
    /// token it is; nothing is stored until [`Self::sign_in`].
    pub async fn auth_poll(&self) -> Result<Polled> {
        let (Some(client_id), Some(mut device)) = (&self.cfg.client_id, self.rt().device.clone()) else {
            return Err(Error::Invalid("sign-in was not started".into()));
        };
        let token = match auth::poll(&self.gh, client_id, &mut device).await? {
            Ok(token) => token,
            Err(poll) => {
                let mut rt = self.rt();
                rt.device = matches!(poll, AuthPoll::Pending { .. }).then_some(device);
                return Ok(Polled::Waiting(poll));
            }
        };
        self.rt().device = None;
        Ok(Polled::Done(self.identify(token).await?))
    }

    /// Ask GitHub whose personal access token (pasted by the user) this is.
    /// Nothing is stored until [`Self::sign_in`]; a rejected token is
    /// `Error::Unauthorized`.
    pub async fn check_token(&self, token: &str) -> Result<Identity> {
        let token = token.trim();
        if token.is_empty() {
            return Err(Error::Invalid("Paste a token first.".into()));
        }
        self.identify(token.to_owned()).await
    }

    async fn identify(&self, token: String) -> Result<Identity> {
        let (viewer, me) = sync::whoami(&self.gh, &token).await?;
        Ok(Identity { viewer, me, token })
    }

    /// Store the token of `identity` and wake sync. Another user's than the
    /// database's is refused: each account has its own database.
    pub async fn sign_in(&self, identity: Identity) -> Result<()> {
        let Identity { viewer, me, token } = identity;
        let _identity = self.identity.lock().await;
        let owner = read(&self.db, |c| Ok(sync::viewer(c)?)).await?;
        if let Some(owner) = owner.filter(|o| o.id != viewer.id) {
            return Err(Error::Invalid(wrong_user(&viewer, &owner)));
        }
        let (entry, saved) = (auth::user_entry(viewer.id), token.clone());
        self.tokens(move |t| t.store(&entry, &saved)).await??;
        write(&self.db, |c| Ok(fl_db::queries::layout::delete_setting(c, SIGNED_OUT)?)).await?;
        self.accept(viewer, me, token).await?;
        self.wake();
        self.wake_actions.notify_one();
        Ok(())
    }

    /// The database's user (`None` until a token claims it).
    pub async fn owner(&self) -> Result<Option<Viewer>> {
        read(&self.db, |c| Ok(sync::viewer(c)?)).await
    }

    /// Use `token` from now on: GitHub said it belongs to `viewer`, who is (or
    /// now becomes) the database's user. The caller holds `identity`.
    async fn accept(&self, viewer: Viewer, me: Value, token: String) -> Result<()> {
        write(&self.db, move |c| {
            let tx = c.transaction()?;
            sync::save_viewer(&tx, &viewer, &me)?;
            Ok(tx.commit()?)
        })
        .await?;
        {
            let mut rt = self.rt();
            rt.token = Some(token);
            rt.blocked = None;
            rt.device = None;
            rt.error = None;
            rt.inbox_error = None;
        }
        self.emit(Scope::SYNC);
        Ok(())
    }

    /// The database's user, and where its token may be.
    async fn sources(&self) -> Result<(Option<Viewer>, Vec<Source>)> {
        let (owner, signed_out) = read(&self.db, |c| {
            Ok((sync::viewer(c)?, fl_db::queries::layout::setting(c, SIGNED_OUT)?.is_some()))
        })
        .await?;
        let sources = auth::sources(&*self.cfg.tokens, owner.as_ref(), signed_out);
        Ok((owner, sources))
    }

    /// Delete the stored token and use no other one until the next sign-in.
    /// Cached data and unsent actions stay, for the same user.
    pub async fn sign_out(&self) -> Result<()> {
        let _identity = self.identity.lock().await;
        let (owner, sources) = self.sources().await?;
        // A check moves the shared entry if it is this user's, so one still
        // there after a check, passed or failed, is not (or GitHub rejected it).
        // Once signed out, it is no source: a second sign-out leaves it too.
        let unchecked = {
            let rt = self.rt();
            let shared = Source::Stored(auth::SHARED_ENTRY.into());
            rt.token.is_none() && rt.blocked.is_none() && sources.contains(&shared)
        };
        write(&self.db, |c| Ok(fl_db::queries::layout::set_setting(c, SIGNED_OUT, "true")?)).await?;
        {
            let mut rt = self.rt();
            rt.token = None;
            rt.blocked = None;
            rt.device = None;
            rt.asked.clear();
        }
        self.emit(Scope::SYNC);
        self.tokens(move |t| {
            if let Some(owner) = owner {
                t.delete(&auth::user_entry(owner.id))?;
            }
            if unchecked { t.delete(auth::SHARED_ENTRY) } else { Ok(()) }
        })
        .await?
    }
}
