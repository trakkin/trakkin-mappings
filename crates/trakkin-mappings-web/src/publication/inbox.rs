use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as DbJson;
use trakkin_mappings_language::Digest;

use super::github;
use crate::{
    auth::{self, Permission},
    author::DraftItem,
    github::PullStatus,
    response::WebResult,
    state::WebState,
};

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct Cursor {
    #[serde(default)]
    #[param(required = false)]
    after: i64,
}

#[derive(Serialize, sqlx::FromRow, utoipa::ToSchema)]
pub(crate) struct Submission {
    id: i64,
    login: String,
    revision: String,
    pull_number: i64,
    repository: String,
    status: PullStatus,
    #[schema(value_type = Vec<DraftItem>)]
    edits: DbJson<Vec<DraftItem>>,
    #[schema(value_type = BTreeMap<String, String>)]
    originals: DbJson<BTreeMap<Digest, String>>,
}

#[utoipa::path(
    get, path = "/api/changes/review",
    operation_id = "getSubmission",
    summary = "Get the next contribution awaiting review",
    params(Cursor),
    responses(
        (status = 200, description = "Get the next contribution awaiting review", body = Option<Submission>),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn review(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(cursor): Query<Cursor>,
) -> WebResult<Json<Option<Submission>>> {
    let user = auth::authorized(&app, &headers, Permission::Review).await?;
    let indexed = app.require_indexed().await?;
    let github = github(&app)?;
    github.upstream.target(&indexed)?;
    let submission = sqlx::query_as(
        "SELECT
             id,
             login,
             revision,
             pull_number,
             repository,
             status,
             edits,
             originals
         FROM mappings_web.current_submission
         WHERE
             delivered
             AND status IN ('open', 'changes_requested', 'approved')
             AND id > $1
             AND account <> $2
             AND instance = $3
             AND repository = $4 AND base_branch = $5
         ORDER BY id LIMIT 1",
    )
    .bind(cursor.after)
    .bind(user.id)
    .bind(indexed.instance)
    .bind(github.api.repository.as_str())
    .bind(indexed.location.branch())
    .fetch_optional(&app.pool)
    .await?;
    Ok(Json(submission))
}
