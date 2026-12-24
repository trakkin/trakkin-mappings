mod access;
mod oauth;
mod seal;
mod session;

use std::{collections::BTreeMap, time::Duration};

use anyhow::Result;
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::Response,
};
use trakkin_mappings_language::Digest;
use trakkin_web::PublicUrl;

use crate::{
    author,
    presentation::{SourceLabel, source_labels},
    response::{WebError, WebResult},
    state::{App, WebState},
};

pub(crate) use access::{Admins, Permission, Role};
pub(crate) use oauth::{CALLBACK_PATH, OAuth, callback, login, logout};

#[derive(Clone, Debug)]
pub(crate) struct Account {
    pub id: i64,
    pub login: String,
    pub role: Role,
    pub csrf: String,
    session: String,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub(crate) struct Session {
    sign_in: bool,
    #[schema(required = true)]
    runner: Option<&'static str>,
    sources: BTreeMap<&'static str, SourceLabel>,
    #[schema(required = true)]
    account: Option<SessionAccount>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
struct SessionAccount {
    id: i64,
    login: String,
    can_review: bool,
    can_administer: bool,
    /// The number of changes in the account's draft.
    draft: i32,
    csrf: String,
}

impl Account {
    pub(crate) fn may(&self, permission: Permission) -> bool {
        self.role.grants(permission)
    }
}

#[utoipa::path(
    get, path = "/api/session",
    operation_id = "getSession",
    summary = "Get the runner's sources, the current account and available sign-in options",
    responses(
        (status = 200, description = "Get the runner's sources, the current account and available sign-in options", body = Session),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn session(
    State(app): State<WebState>,
    headers: HeaderMap,
) -> WebResult<Json<Session>> {
    let account = match account(&app, &headers).await? {
        Some(user) => Some(SessionAccount {
            id: user.id,
            login: user.login,
            can_review: user.role.grants(Permission::Review),
            can_administer: user.role.grants(Permission::Administer),
            draft: author::draft_size(&app, user.id).await?,
            csrf: user.csrf,
        }),
        None => None,
    };
    Ok(Json(Session {
        sign_in: app.github.is_some(),
        runner: trakkin_mappings_source::registry::runner(),
        sources: source_labels(),
        account,
    }))
}

pub(crate) async fn account(app: &App, headers: &HeaderMap) -> WebResult<Option<Account>> {
    match (&app.github, cookie(headers, session::COOKIE)) {
        (Some(github), Some(session)) => {
            session::resolve(
                &app.pool,
                &github.api,
                &github.oauth,
                &github.admins,
                session,
            )
            .await
        }
        _ => Ok(None),
    }
}

pub(crate) async fn required(app: &App, headers: &HeaderMap) -> WebResult<Account> {
    account(app, headers).await?.ok_or_else(|| {
        WebError::new(
            StatusCode::UNAUTHORIZED,
            "Sign in with GitHub to contribute.",
        )
    })
}

pub(crate) async fn authorized(
    app: &App,
    headers: &HeaderMap,
    permission: Permission,
) -> WebResult<Account> {
    let account = required(app, headers).await?;
    if account.may(permission) {
        Ok(account)
    } else {
        Err(WebError::new(
            StatusCode::FORBIDDEN,
            "Your account does not have access to this page.",
        ))
    }
}

pub(crate) fn check_csrf(account: &Account, csrf: &str) -> WebResult<()> {
    if csrf == account.csrf {
        Ok(())
    } else {
        Err(WebError::new(
            StatusCode::FORBIDDEN,
            "Invalid form token. Reload the page and try again.",
        ))
    }
}

pub(crate) fn token() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(hex::encode(bytes))
}

fn hash(value: &str) -> String {
    Digest::of_bytes(value.as_bytes()).to_string()
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find(|(key, value)| {
            *key == name && value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
        })
        .map(|(_, value)| hash(value))
}

fn set_cookie(
    mut response: Response,
    name: &str,
    value: &str,
    lifetime: Duration,
    public_url: &PublicUrl,
) -> WebResult {
    let path = match public_url.prefix() {
        "" => "/",
        prefix => prefix,
    };
    let flag = if public_url.secure_cookies() {
        "; Secure"
    } else {
        ""
    };
    let age = lifetime.as_secs();
    response.headers_mut().append(
        header::SET_COOKIE,
        HeaderValue::from_str(&format!(
            "{name}={value}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={age}{flag}"
        ))?,
    );
    Ok(response)
}

#[cfg(test)]
mod tests;
