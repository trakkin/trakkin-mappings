use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use serde_json::Value;

use super::{github, submissions};
use crate::{
    response::{WebError, WebResult},
    state::WebState,
};

pub(crate) async fn webhook(
    State(app): State<WebState>,
    headers: HeaderMap,
    body: Bytes,
) -> WebResult<StatusCode> {
    let github = github(&app)?;
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    if !header("x-hub-signature-256").is_some_and(|s| github.installation.verify(s, &body)) {
        return Err(WebError::new(
            StatusCode::UNAUTHORIZED,
            "Invalid GitHub webhook signature.",
        ));
    }
    if matches!(
        header("x-github-event"),
        Some("pull_request" | "pull_request_review")
    ) {
        let payload: Value =
            serde_json::from_slice(&body).map_err(|_| WebError::bad("Invalid webhook body."))?;
        if payload["installation"]["id"] == github.installation.id
            && payload["repository"]["full_name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(github.api.repository.as_str()))
        {
            let number = payload["pull_request"]["number"]
                .as_i64()
                .filter(|n| *n > 0)
                .ok_or_else(|| WebError::bad("Missing pull request number."))?;
            let pull = &payload["pull_request"];
            submissions::reconcile(
                &app,
                number,
                pull["head"]["ref"].as_str(),
                pull["user"]["id"].as_i64(),
            )
            .await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
