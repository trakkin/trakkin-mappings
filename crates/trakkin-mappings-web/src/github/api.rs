use std::{fmt, time::Duration};

use anyhow::Result;
use reqwest::{Client, Method, StatusCode};
use serde_json::Value;

use super::Repository;
use crate::{auth::Role, response::WebError};

#[derive(Clone)]
pub(crate) struct Api {
    client: Client,
    base: String,
    pub(crate) repository: Repository,
}

pub(crate) struct Identity {
    pub(crate) id: i64,
    pub(crate) login: String,
}

#[derive(Debug)]
pub(crate) enum ApiError {
    Unreachable,
    Unauthorized,
    Denied,
    Missing,
    Failed(StatusCode),
    Unreadable,
}

impl Api {
    pub(crate) fn new(base: &str, repository: Repository) -> Result<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Trakkin-Mappings")
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self {
            client,
            base: base.into(),
            repository,
        })
    }

    pub(super) async fn get(&self, path: &str, token: &str) -> Result<Option<Value>, ApiError> {
        self.request(Method::GET, path, token, None).await
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<Option<Value>, ApiError> {
        let mut request = self.client.request(method, format!("{}{path}", self.base));
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|_| ApiError::Unreachable)?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED => Err(ApiError::Unauthorized),
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(ApiError::Denied),
            status if !status.is_success() => Err(ApiError::Failed(status)),
            _ => Ok(Some(
                response.json().await.map_err(|_| ApiError::Unreadable)?,
            )),
        }
    }

    pub(super) async fn required(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<Value, ApiError> {
        self.request(method, path, token, body)
            .await?
            .ok_or(ApiError::Missing)
    }

    pub(crate) async fn identity(&self, token: &str) -> Result<Identity, ApiError> {
        let identity = self.get("/user", token).await?.ok_or(ApiError::Missing)?;
        let id = identity["id"].as_i64().ok_or(ApiError::Unreadable)?;
        let login = identity["login"]
            .as_str()
            .filter(|value| {
                !value.is_empty()
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
            .ok_or(ApiError::Unreadable)?;
        Ok(Identity {
            id,
            login: login.to_owned(),
        })
    }

    pub(crate) async fn role(&self, token: &str) -> Result<Role, ApiError> {
        let path = format!("/repos/{}", self.repository);
        Ok(match self.get(&path, token).await? {
            Some(repository) => Role::from_permissions(&repository["permissions"]),
            None => Role::Contributor,
        })
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable => formatter.write_str("GitHub could not be reached"),
            Self::Unauthorized => formatter.write_str("GitHub rejected the token"),
            Self::Denied => formatter.write_str("GitHub denied or rate limited the request"),
            Self::Missing => formatter.write_str("GitHub could not find the resource"),
            Self::Failed(status) => write!(formatter, "GitHub returned {status}"),
            Self::Unreadable => formatter.write_str("GitHub returned an unreadable response"),
        }
    }
}

impl From<ApiError> for WebError {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::Unreachable => {
                Self::unavailable("GitHub could not be reached. Try again shortly.")
            }
            ApiError::Unauthorized => Self::new(
                StatusCode::FORBIDDEN,
                "GitHub authorization expired. Authorize again.",
            ),
            ApiError::Denied => Self::unavailable(
                "GitHub denied this operation or rate limited it. Check authorization and retry after the limit resets.",
            ),
            ApiError::Missing => Self::unavailable("GitHub could not find the requested resource."),
            ApiError::Failed(status) => {
                Self::unavailable(format!("GitHub returned {status}. Try again shortly."))
            }
            ApiError::Unreadable => Self::unavailable("GitHub returned an unreadable response."),
        }
    }
}
