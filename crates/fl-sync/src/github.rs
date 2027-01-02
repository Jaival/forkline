//! Thin GitHub HTTP client. Every response goes through `classify`, which
//! turns status codes and rate-limit headers into `Error` variants. Base
//! URLs are configurable so tests run against a local mock server.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use reqwest::header::{self, HeaderMap};
use reqwest::{Method, StatusCode};
use serde_json::Value;

use crate::{Error, Result, now};

/// Below this many remaining requests, an API rests until the reset.
const LOW_REMAINING: i64 = 50;
/// A limit that does not say when it ends is over after this many seconds.
const LIMIT_PAUSE: i64 = 60;

/// GitHub counts the requests to each of these separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Rest,
    Graphql,
}

impl Api {
    pub const ALL: [Self; 2] = [Self::Rest, Self::Graphql];

    /// Its name in `x-ratelimit-resource`.
    fn resource(self) -> &'static str {
        match self {
            Self::Rest => "core",
            Self::Graphql => "graphql",
        }
    }
}

#[derive(Default)]
struct Limits {
    /// Last seen `(remaining, reset)` of each `x-ratelimit-resource`.
    budgets: HashMap<String, (i64, i64)>,
    /// No request to any API before this.
    paused_until: Option<i64>,
}

pub struct Github {
    http: reqwest::Client,
    /// REST base, e.g. `https://api.github.com`. GraphQL is `{api}/graphql`.
    pub api: String,
    /// Web base for OAuth, e.g. `https://github.com`.
    pub web: String,
    limits: Mutex<Limits>,
    /// The last request got no answer.
    offline: AtomicBool,
}

pub struct Resp {
    pub status: u16,
    pub headers: HeaderMap,
    /// `Null` for empty bodies (204, 205, 304).
    pub body: Value,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// URL of the next page from the `Link` header.
    pub fn next_link(&self) -> Option<String> {
        self.header("link")?.split(',').find_map(|part| {
            let (url, rel) = part.split_once(';')?;
            rel.contains("rel=\"next\"")
                .then(|| url.trim().trim_start_matches('<').trim_end_matches('>').to_owned())
        })
    }
}

impl Github {
    pub fn new(api: &str, web: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("Forkline/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .expect("reqwest client with static config");
        Self {
            http,
            api: api.trim_end_matches('/').to_owned(),
            web: web.trim_end_matches('/').to_owned(),
            limits: Mutex::default(),
            offline: AtomicBool::new(false),
        }
    }

    /// Whether the last request, of whatever kind, failed to reach GitHub.
    pub fn offline(&self) -> bool {
        self.offline.load(Ordering::Relaxed)
    }

    fn limits(&self) -> MutexGuard<'_, Limits> {
        self.limits.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Until when `api` must not be asked: its budget is low, or GitHub wants
    /// a pause from all requests.
    pub fn rests_until(&self, api: Api) -> Option<i64> {
        let limits = self.limits();
        let low = limits.budgets.get(api.resource()).filter(|(remaining, _)| *remaining < LOW_REMAINING);
        low.map(|(_, reset)| *reset).max(limits.paused_until).filter(|t| *t > now())
    }

    /// Ask nothing at all for `secs` seconds.
    fn pause(&self, secs: i64) -> Error {
        let until = now() + secs;
        self.limits().paused_until = Some(until);
        Error::RateLimited { until }
    }

    /// REST call. `path_or_url` is either `/path` (joined to `api`) or a full
    /// URL (from a `Link` header). `extra` adds conditional headers.
    pub async fn rest(
        &self,
        token: &str,
        method: Method,
        path_or_url: &str,
        body: Option<&Value>,
        extra: &[(&str, &str)],
    ) -> Result<Resp> {
        let url = if path_or_url.starts_with("http") {
            path_or_url.to_owned()
        } else {
            format!("{}{path_or_url}", self.api)
        };
        let mut req = self.http.request(method, url).bearer_auth(token).header("X-GitHub-Api-Version", "2022-11-28");
        // An Accept in `extra` (a media type such as star+json) replaces the default.
        if !extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("accept")) {
            req = req.header(header::ACCEPT, "application/vnd.github+json");
        }
        for (k, v) in extra {
            req = req.header(*k, *v);
        }
        if let Some(b) = body {
            req = req.json(b);
        }
        self.send(req).await
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Resp> {
        let result = match req.send().await {
            Ok(resp) => self.classify(resp).await,
            Err(e) => Err(net(e)),
        };
        self.offline.store(matches!(result, Err(Error::Network(_))), Ordering::Relaxed);
        result
    }

    /// GraphQL call. Returns `data`; GraphQL `errors` become `Error::Api`
    /// (422) or `RateLimited`.
    pub async fn graphql(&self, token: &str, query: &str, vars: Value) -> Result<Value> {
        let (data, errors) = self.graphql_partial(token, query, vars).await?;
        if errors.is_empty() { Ok(data) } else { Err(graphql_error(&errors)) }
    }

    /// As `graphql`, for a query whose fields stand alone: the data that came
    /// back, and the errors of the fields that did not.
    pub async fn graphql_partial(&self, token: &str, query: &str, vars: Value) -> Result<(Value, Vec<Value>)> {
        let body = serde_json::json!({ "query": query, "variables": vars });
        let url = format!("{}/graphql", self.api);
        let mut r = self.rest(token, Method::POST, &url, Some(&body), &[]).await?;
        let errors = take_array(&mut r.body["errors"]);
        if errors.iter().any(|e| e["type"] == "RATE_LIMITED") {
            let until = self.rests_until(Api::Graphql).unwrap_or(now() + LIMIT_PAUSE);
            self.limits().budgets.insert(Api::Graphql.resource().into(), (0, until));
            return Err(Error::RateLimited { until });
        }
        Ok((r.body["data"].take(), errors))
    }

    /// The items of `resp` and of the pages its `Link` header leads to, at most
    /// `max` pages in all. Empty for a 304.
    pub async fn rest_all(&self, token: &str, mut resp: Resp, max: usize) -> Result<Vec<Value>> {
        let mut items = Vec::new();
        if resp.status == 304 {
            return Ok(items);
        }
        items.append(&mut take_array(&mut resp.body));
        for _ in 1..max {
            let Some(next) = resp.next_link() else { break };
            resp = self.rest(token, Method::GET, &next, None, &[]).await?;
            items.append(&mut take_array(&mut resp.body));
        }
        Ok(items)
    }

    /// Page the GraphQL connection at `path` in the answer, at most `max`
    /// pages. The query takes its cursor from `$after`.
    pub fn graphql_pages<'a>(&'a self, token: &'a str, query: &'a str, vars: Value, path: &'a [&'a str], max: usize) -> Pages<'a> {
        Pages { gh: self, token, query, vars, path, left: max }
    }

    /// OAuth endpoints on the web host (form body, JSON answer, no token).
    pub async fn oauth(&self, path: &str, form: &[(&str, &str)]) -> Result<Value> {
        let req = self.http.post(format!("{}{path}", self.web)).header(header::ACCEPT, "application/json").form(form);
        Ok(self.send(req).await?.body)
    }

    async fn classify(&self, resp: reqwest::Response) -> Result<Resp> {
        let status = resp.status();
        let api = if resp.url().path().ends_with("/graphql") { Api::Graphql } else { Api::Rest };
        let headers = resp.headers().clone();
        let num = |name: &str| {
            headers.get(name).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<i64>().ok())
        };
        let remaining = num("x-ratelimit-remaining");
        let reset = num("x-ratelimit-reset");
        if let (Some(rem), Some(reset)) = (remaining, reset) {
            let resource = headers.get("x-ratelimit-resource").and_then(|v| v.to_str().ok()).unwrap_or(api.resource());
            self.limits().budgets.insert(resource.to_owned(), (rem, reset));
        }
        let retry_after = num("retry-after");
        let text = resp.text().await.map_err(net)?;
        let good = status.is_success() || status == StatusCode::NOT_MODIFIED;
        let body: Value = match serde_json::from_str(&text) {
            Ok(body) => body,
            // A proxy or the sign-in page of a network answered, not GitHub.
            Err(_) if good && !text.trim().is_empty() => return Err(Error::Network("the answer is not JSON".into())),
            Err(_) => Value::Null,
        };
        let code = status.as_u16();
        if good {
            return Ok(Resp { status: code, headers, body });
        }
        let mut message = body["message"].as_str().unwrap_or("request failed").to_owned();
        // The reason of a 422 is here, as text or as an object with a message.
        let reasons = body["errors"].as_array().into_iter().flatten();
        let reasons: Vec<_> = reasons.filter_map(|e| e.as_str().or(e["message"].as_str())).collect();
        if !reasons.is_empty() {
            message = format!("{message}: {}", reasons.join("; "));
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(Error::Unauthorized);
        }
        if status == StatusCode::FORBIDDEN || status == StatusCode::TOO_MANY_REQUESTS {
            if let Some(secs) = retry_after {
                return Err(self.pause(secs));
            }
            // This budget is noted above.
            if let (Some(0), Some(until)) = (remaining, reset) {
                return Err(Error::RateLimited { until });
            }
            if remaining == Some(0) || message.to_ascii_lowercase().contains("rate limit") {
                return Err(self.pause(LIMIT_PAUSE));
            }
        }
        Err(Error::Api { status: code, message })
    }
}

/// Pages of one GraphQL connection; see `Github::graphql_pages`.
pub struct Pages<'a> {
    gh: &'a Github,
    token: &'a str,
    query: &'a str,
    vars: Value,
    path: &'a [&'a str],
    /// Pages that may still be read; 0 after the last one.
    left: usize,
}

impl Pages<'_> {
    /// Go on after a page read elsewhere, given its `pageInfo`. A connection
    /// that asks for `hasPreviousPage startCursor` pages backwards.
    pub fn resume(&mut self, info: &Value) {
        let more = info["hasNextPage"].as_bool().or(info["hasPreviousPage"].as_bool());
        match info["endCursor"].as_str().or(info["startCursor"].as_str()) {
            Some(cursor) if more == Some(true) => self.vars["after"] = cursor.into(),
            _ => self.left = 0,
        }
    }

    /// The nodes of the next page; `None` after the last page or `max` pages.
    pub async fn next(&mut self) -> Result<Option<Vec<Value>>> {
        if self.left == 0 {
            return Ok(None);
        }
        self.left -= 1;
        let mut data = self.gh.graphql(self.token, self.query, self.vars.clone()).await?;
        let page = self.path.iter().fold(&mut data, |v, key| &mut v[*key]);
        let nodes = take_array(&mut page["nodes"]);
        let info = page["pageInfo"].take();
        self.resume(&info);
        Ok(Some(nodes))
    }
}

/// Errors of a GraphQL answer as one.
pub fn graphql_error(errors: &[Value]) -> Error {
    let message = errors.iter().filter_map(|e| e["message"].as_str()).collect::<Vec<_>>().join("; ");
    Error::Api { status: 422, message }
}

/// The items of a JSON array; empty for anything else.
fn take_array(v: &mut Value) -> Vec<Value> {
    v.as_array_mut().map(std::mem::take).unwrap_or_default()
}

/// Network error text without the URL (it may carry query parameters).
fn net(e: reqwest::Error) -> Error {
    Error::Network(e.without_url().to_string())
}
