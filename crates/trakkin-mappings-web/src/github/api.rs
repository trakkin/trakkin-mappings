use std::time::Duration;

use anyhow::Result;
use reqwest::{Client, StatusCode};
use serde_json::Value;

use crate::response::WebError;

const API: &str = "https://api.github.com";

pub(crate) struct Api {
    client: Client,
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
    pub(crate) fn new() -> Result<Self> {
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Trakkin-Mappings")
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { client })
    }

    async fn get(&self, path: &str, token: &str) -> Result<Value, ApiError> {
        let response = self
            .client
            .get(format!("{API}{path}"))
            .bearer_auth(token)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|_| ApiError::Unreachable)?;
        match response.status() {
            StatusCode::NOT_FOUND => Err(ApiError::Missing),
            StatusCode::UNAUTHORIZED => Err(ApiError::Unauthorized),
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(ApiError::Denied),
            status if !status.is_success() => Err(ApiError::Failed(status)),
            _ => response.json().await.map_err(|_| ApiError::Unreadable),
        }
    }

    pub(crate) async fn identity(&self, token: &str) -> Result<Identity, ApiError> {
        let identity = self.get("/user", token).await?;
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
