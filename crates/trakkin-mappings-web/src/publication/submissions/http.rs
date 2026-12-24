use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as DbJson;
use trakkin_mappings_language::Digest;

use super::{Action, Submission, list, manage};
use crate::{
    auth::{self, Permission},
    author::DraftItem,
    publication::{
        changes::{self, ChangeDetails},
        github,
    },
    response::{WebError, WebResult},
    search::page_size,
    state::WebState,
};

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct SubmissionsQuery {
    /// Lists what others submitted and still needs a review.
    #[serde(default)]
    #[param(required = false)]
    review: bool,
    cursor: Option<i64>,
    limit: Option<u32>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Submissions {
    submissions: Vec<Submission>,
    #[schema(required = true)]
    next: Option<String>,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct SubmissionQuery {
    id: i64,
}

#[derive(sqlx::FromRow)]
struct Submitted {
    account: i64,
    edits: DbJson<Vec<DraftItem>>,
    originals: DbJson<BTreeMap<Digest, String>>,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manage {
    csrf: String,
    id: i64,
    version: i64,
    action: Action,
}

#[utoipa::path(
    get, path = "/api/submissions",
    operation_id = "listSubmissions",
    summary = "List your submissions, or those that need a review",
    params(SubmissionsQuery),
    responses(
        (status = 200, description = "List your submissions, or those that need a review", body = Submissions),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn submissions(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<SubmissionsQuery>,
) -> WebResult<Json<Submissions>> {
    let user = if query.review {
        auth::authorized(&app, &headers, Permission::Review).await?
    } else {
        auth::required(&app, &headers).await?
    };
    let limit = page_size(query.limit) as usize;
    let mut submissions = if query.review {
        let indexed = app.require_indexed().await?;
        github(&app)?.upstream.target(&indexed)?;
        list(&app.pool, user.id, Some(&indexed), query.cursor, limit + 1).await?
    } else {
        list(&app.pool, user.id, None, query.cursor, limit + 1).await?
    };
    let more = submissions.len() > limit;
    submissions.truncate(limit);
    Ok(Json(Submissions {
        next: submissions
            .last()
            .filter(|_| more)
            .map(|submission| submission.id.to_string()),
        submissions,
    }))
}

#[utoipa::path(
    get, path = "/api/submission",
    operation_id = "getSubmission",
    summary = "Compare the mappings that a submission changes",
    params(SubmissionQuery),
    responses(
        (status = 200, description = "Compare the mappings that a submission changes", body = Vec<ChangeDetails>),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn submission(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<SubmissionQuery>,
) -> WebResult<Json<Vec<ChangeDetails>>> {
    let user = auth::required(&app, &headers).await?;
    let submitted: Option<Submitted> = sqlx::query_as(
        "SELECT account, edits, originals
         FROM mappings_web.current_submission WHERE id = $1",
    )
    .bind(query.id)
    .fetch_optional(&app.pool)
    .await?;
    let submitted = submitted
        .filter(|submitted| submitted.account == user.id || user.may(Permission::Review))
        .ok_or_else(|| WebError::new(StatusCode::NOT_FOUND, "Submission not found."))?;
    let changes = changes::details(&app, submitted.edits.0, &submitted.originals).await?;
    Ok(Json(changes))
}

#[utoipa::path(
    post, path = "/api/submission",
    operation_id = "manageSubmission",
    summary = "Edit, withdraw or synchronize your pull request",
    request_body = Manage,
    responses(
        (status = 204, description = "Submission updated"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn update(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Manage>,
) -> WebResult<StatusCode> {
    let user = auth::required(&app, &headers).await?;
    auth::check_csrf(&user, &form.csrf)?;
    manage(&app, user.id, form.id, form.version, form.action).await?;
    Ok(StatusCode::NO_CONTENT)
}
