use std::{env, time::Duration};

use anyhow::{Context, Result, ensure};
use axum::{
    Form,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use trakkin_web::{PublicUrl, with_query};

use super::{
    check_csrf, cookie, hash, required,
    seal::Seal,
    session::{self, COOKIE as SESSION_COOKIE, LIFETIME as SESSION_LIFETIME},
    set_cookie, token,
};
use crate::{
    github::{GitHub, Identity},
    response::{WebError, WebResult},
    state::{App, WebState},
};

pub(crate) const CALLBACK_PATH: &str = "/auth/github/callback";
const GITHUB: &str = "https://github.com";
const STATE_COOKIE: &str = "trakkin_oauth";
const ATTEMPT_LIFETIME: Duration = Duration::from_secs(10 * 60);

struct Credentials {
    id: String,
    secret: String,
}

#[derive(Deserialize)]
pub(super) struct Grant {
    pub(super) access_token: String,
    #[serde(default)]
    scope: String,
    pub(super) refresh_token: Option<String>,
    pub(super) expires_in: Option<u32>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Reply {
    Failed { error: String },
    Granted(Grant),
}

pub(super) enum Renewal {
    Renewed(Grant),
    Rejected,
    Unavailable,
}

pub(crate) struct OAuth {
    authorize_endpoint: String,
    token_endpoint: String,
    callback_url: String,
    sign_in: Credentials,
    client: Client,
    pub(super) seal: Seal,
}

#[derive(Deserialize)]
pub(crate) struct Login {
    next: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Callback {
    state: String,
    code: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct Logout {
    csrf: String,
}

impl Credentials {
    fn from_env() -> Result<Self> {
        let id = env::var("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_ID")
            .context("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_ID is required")?;
        let secret = env::var("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_SECRET")
            .context("TRAKKIN_MAPPINGS_WEB_GITHUB_CLIENT_SECRET is required")?;
        ensure!(
            !id.is_empty() && !secret.is_empty(),
            "Empty OAuth client credentials"
        );
        Ok(Self { id, secret })
    }
}

impl Grant {
    fn valid(&self) -> bool {
        let valid_token =
            |token: &str| !token.is_empty() && token.bytes().all(|b| b.is_ascii_graphic());
        self.scope.is_empty()
            && valid_token(&self.access_token)
            && match (&self.refresh_token, self.expires_in) {
                (None, None) => true,
                (Some(token), Some(1..)) => valid_token(token),
                _ => false,
            }
    }
}

impl OAuth {
    pub(crate) const AUTHORIZE_PATH: &str = "/login/oauth/authorize";
    pub(crate) const TOKEN_PATH: &str = "/login/oauth/access_token";

    pub(crate) fn from_env(public_url: &PublicUrl) -> Result<Self> {
        Self::new(
            format!("{GITHUB}{}", Self::AUTHORIZE_PATH),
            format!("{GITHUB}{}", Self::TOKEN_PATH),
            public_url,
            Credentials::from_env()?,
        )
    }

    fn new(
        authorize_endpoint: String,
        token_endpoint: String,
        public_url: &PublicUrl,
        sign_in: Credentials,
    ) -> Result<Self> {
        let client = Client::builder()
            .user_agent("Trakkin-Mappings")
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            authorize_endpoint,
            token_endpoint,
            callback_url: public_url
                .absolute(CALLBACK_PATH)
                .context("TRAKKIN_MAPPINGS_WEB_PUBLIC_URL is required for GitHub")?,
            seal: Seal::derive(&sign_in.secret),
            sign_in,
            client,
        })
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn testing(origin: &str, public_url: &PublicUrl) -> Self {
        let sign_in = Credentials {
            id: "client-id".into(),
            secret: "client-secret".into(),
        };
        Self::new(
            public_url.absolute(Self::AUTHORIZE_PATH).unwrap(),
            format!("{origin}{}", public_url.path(Self::TOKEN_PATH)),
            public_url,
            sign_in,
        )
        .unwrap()
    }

    fn authorize_url(&self, state: &str) -> String {
        with_query(
            self.authorize_endpoint.clone(),
            &[
                ("client_id", &self.sign_in.id),
                ("redirect_uri", self.callback_url.as_str()),
                ("state", state),
                ("scope", ""),
            ],
        )
    }

    async fn request_token(&self, body: Value) -> WebResult<Reply> {
        let unavailable =
            || WebError::unavailable("GitHub authorization is unavailable. Try again shortly.");
        let response = self
            .client
            .post(&self.token_endpoint)
            .header(header::ACCEPT, "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|_| unavailable())?;
        let status = response.status();
        match response.json::<Reply>().await {
            Ok(Reply::Granted(grant)) if status.is_success() && grant.valid() => {
                Ok(Reply::Granted(grant))
            }
            Ok(error @ Reply::Failed { .. })
                if status.is_success()
                    || matches!(status, StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED) =>
            {
                Ok(error)
            }
            _ => Err(unavailable()),
        }
    }

    async fn exchange(&self, code: &str) -> WebResult<Grant> {
        let credentials = &self.sign_in;
        let reply = self
            .request_token(json!({
                "client_id": credentials.id,
                "client_secret": credentials.secret,
                "code": code,
                "redirect_uri": self.callback_url.as_str(),
            }))
            .await?;
        match reply {
            Reply::Granted(grant) => Ok(grant),
            Reply::Failed { .. } => Err(WebError::bad(
                "GitHub could not authorize this request. Start sign-in again.",
            )),
        }
    }

    pub(super) async fn renew(&self, refresh_token: &str) -> Renewal {
        let reply = self
            .request_token(json!({
                "client_id": self.sign_in.id,
                "client_secret": self.sign_in.secret,
                "grant_type": "refresh_token",
                "refresh_token": refresh_token,
            }))
            .await;
        match reply {
            Ok(Reply::Granted(grant)) if grant.refresh_token.is_some() => Renewal::Renewed(grant),
            Ok(Reply::Failed { error })
                if matches!(error.as_str(), "bad_refresh_token" | "invalid_grant") =>
            {
                Renewal::Rejected
            }
            _ => Renewal::Unavailable,
        }
    }
}

fn github(app: &App) -> WebResult<&GitHub> {
    app.github
        .as_ref()
        .ok_or_else(|| WebError::unavailable("GitHub sign-in is not configured."))
}

fn local(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains(|c: char| c == '\\' || c.is_control())
}

pub(crate) async fn login(State(app): State<WebState>, Query(login): Query<Login>) -> WebResult {
    let oauth = &github(&app)?.oauth;
    let state = token()?;
    let authorize = oauth.authorize_url(&state);
    let next = login.next.as_deref().filter(|path| local(path));
    let destination = app.public_url.path(next.unwrap_or("/contribute"));
    let mut transaction = app.pool.begin().await?;
    sqlx::query("DELETE FROM mappings_web.oauth_attempt WHERE expires_at <= now()")
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        r#"
INSERT INTO mappings_web.oauth_attempt (hash, destination, expires_at)
VALUES ($1, $2, now() + $3)
"#,
    )
    .bind(hash(&state))
    .bind(destination)
    .bind(ATTEMPT_LIFETIME)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    set_cookie(
        Redirect::to(&authorize).into_response(),
        STATE_COOKIE,
        &state,
        ATTEMPT_LIFETIME,
        &app.public_url,
    )
}

pub(crate) async fn callback(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(callback): Query<Callback>,
) -> WebResult {
    let github = github(&app)?;
    let state = hash(&callback.state);
    if cookie(&headers, STATE_COOKIE).as_deref() != Some(&state) {
        return Err(WebError::bad(
            "OAuth state did not match. Start sign-in again.",
        ));
    }
    let destination: String = sqlx::query_scalar(
        r#"
DELETE FROM mappings_web.oauth_attempt
WHERE hash = $1 AND expires_at > now()
RETURNING destination
"#,
    )
    .bind(state)
    .fetch_optional(&app.pool)
    .await?
    .ok_or_else(|| WebError::bad("This sign-in attempt expired."))?;
    let code = callback
        .code
        .ok_or_else(|| WebError::bad("GitHub authorization was not granted."))?;
    let grant = github.oauth.exchange(&code).await?;
    let identity = github.api.identity(&grant.access_token).await?;
    let response = sign_in(&app, github, &headers, &identity, &grant, &destination).await?;
    set_cookie(response, STATE_COOKIE, "", Duration::ZERO, &app.public_url)
}

async fn sign_in(
    app: &App,
    github: &GitHub,
    headers: &HeaderMap,
    identity: &Identity,
    grant: &Grant,
    destination: &str,
) -> WebResult<Response> {
    let role = github.api.role(&grant.access_token).await?;
    let secret = session::start(
        &app.pool,
        &github.oauth.seal,
        cookie(headers, SESSION_COOKIE).as_deref(),
        identity,
        role,
        grant,
    )
    .await?;
    set_cookie(
        Redirect::to(destination).into_response(),
        SESSION_COOKIE,
        &secret,
        SESSION_LIFETIME,
        &app.public_url,
    )
}

pub(crate) async fn logout(
    State(app): State<WebState>,
    headers: HeaderMap,
    Form(form): Form<Logout>,
) -> WebResult {
    let account = required(&app, &headers).await?;
    check_csrf(&account, &form.csrf)?;
    session::end(&app.pool, &account.session).await?;
    set_cookie(
        Redirect::to(&app.public_url.path("/")).into_response(),
        SESSION_COOKIE,
        "",
        Duration::ZERO,
        &app.public_url,
    )
}
