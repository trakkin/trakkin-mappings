use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::Digest;

use super::{
    build_preview,
    changes::{self, ChangeDetails, DraftChange},
    diff::PatchDiff,
    github, submissions,
};
use crate::{
    auth, author,
    github::noreply,
    response::{WebError, WebResult},
    state::WebState,
};

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Draft {
    version: i64,
    changes: Vec<DraftChange>,
    /// The pull request that this draft updates.
    #[schema(required = true)]
    updates: Option<i64>,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ChangeQuery {
    #[param(value_type = String)]
    key: Digest,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Discard {
    csrf: String,
    version: i64,
    /// The change to discard. Without it, the whole draft is discarded.
    #[schema(value_type = Option<String>)]
    key: Option<Digest>,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct PreviewQuery {
    /// A file whose changes to include even if the patch is long.
    file: Option<usize>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct DraftPreview {
    version: i64,
    changes: usize,
    /// The pull request that this draft updates.
    #[schema(required = true)]
    updates: Option<i64>,
    repository: String,
    author_email: String,
    #[schema(required = true)]
    agreement: Option<Agreement>,
    base_branch: String,
    revision: String,
    token: String,
    diff: PatchDiff,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Agreement {
    title: String,
    url: String,
}

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Submit {
    csrf: String,
    version: i64,
    #[schema(value_type = String)]
    preview: Digest,
    accepted_agreement: Option<String>,
    direct: bool,
}

#[utoipa::path(
    get, path = "/api/draft",
    operation_id = "getDraft",
    summary = "List the changes in your draft",
    responses(
        (status = 200, description = "List the changes in your draft", body = Draft),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn draft(
    State(app): State<WebState>,
    headers: HeaderMap,
) -> WebResult<Json<Draft>> {
    let user = auth::required(&app, &headers).await?;
    let (version, items) = author::draft(&app, user.id).await?;
    let editing = submissions::editing(&app.pool, user.id, version).await?;
    Ok(Json(Draft {
        version,
        changes: changes::list(&app, items).await?,
        updates: editing.map(|editing| editing.pull_number),
    }))
}

#[utoipa::path(
    get, path = "/api/draft/change",
    operation_id = "getDraftChange",
    summary = "Compare the two sides of a changed mapping",
    params(ChangeQuery),
    responses(
        (status = 200, description = "Compare the two sides of a changed mapping", body = ChangeDetails),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn change(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<ChangeQuery>,
) -> WebResult<Json<ChangeDetails>> {
    let user = auth::required(&app, &headers).await?;
    let (_, mut items) = author::draft(&app, user.id).await?;
    items.retain(|item| item.key == query.key);
    let originals = changes::originals(&app, &items).await?;
    let mut found = changes::details(&app, items, &originals).await?;
    found.pop().map(Json).ok_or_else(|| {
        WebError::new(
            StatusCode::NOT_FOUND,
            "This change is no longer in your draft.",
        )
    })
}

#[utoipa::path(
    post, path = "/api/draft/discard",
    operation_id = "discardDraft",
    summary = "Discard one change or the whole draft",
    request_body = Discard,
    responses(
        (status = 204, description = "Changes discarded"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn discard(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Discard>,
) -> WebResult<StatusCode> {
    let user = auth::required(&app, &headers).await?;
    auth::check_csrf(&user, &form.csrf)?;
    match form.key {
        Some(key) => {
            let (_, mut items) = author::draft(&app, user.id).await?;
            items.retain(|item| item.key != key);
            author::save(&app, &user, form.version, items).await?;
        }
        None => author::discard(&app, &user, form.version).await?,
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get, path = "/api/draft/preview",
    operation_id = "previewDraft",
    summary = "Check your draft against the mapping repository and show its patch",
    params(PreviewQuery),
    responses(
        (status = 200, description = "Check your draft against the mapping repository and show its patch", body = DraftPreview),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn preview(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<PreviewQuery>,
) -> WebResult<Json<DraftPreview>> {
    let user = auth::required(&app, &headers).await?;
    let (version, items) = author::draft(&app, user.id).await?;
    let editing = submissions::editing(&app.pool, user.id, version).await?;
    let preview = build_preview(&app, &items, editing.as_ref()).await?;
    let files = preview.files;
    let diff = tokio::task::spawn_blocking(move || PatchDiff::new(files, query.file));
    Ok(Json(DraftPreview {
        version,
        changes: items.len(),
        updates: editing.map(|editing| editing.pull_number),
        repository: github(&app)?.api.repository.to_string(),
        author_email: noreply(user.id, &user.login),
        agreement: preview.agreement.map(|agreement| Agreement {
            title: agreement.title,
            url: agreement.url,
        }),
        base_branch: preview.base_branch,
        revision: preview.revision.to_string(),
        token: preview.digest.to_string(),
        diff: diff.await?,
    }))
}

#[utoipa::path(
    post, path = "/api/draft/submit",
    operation_id = "submitDraft",
    summary = "Open or update a pull request, or publish directly as an administrator",
    request_body = Submit,
    responses(
        (status = 204, description = "Pull request synchronized or draft published"),
        (status = 202, description = "Saved for retry after an interrupted delivery"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn submit(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Submit>,
) -> WebResult<StatusCode> {
    let user = if form.direct {
        auth::authorized(&app, &headers, auth::Permission::Administer).await?
    } else {
        auth::required(&app, &headers).await?
    };
    auth::check_csrf(&user, &form.csrf)?;
    let agreement = form.accepted_agreement.as_deref();
    if form.direct {
        submissions::publish(&app, &user, form.version, &form.preview, agreement).await
    } else {
        submissions::submit(
            &app,
            user.id,
            &user.login,
            form.version,
            &form.preview,
            agreement,
        )
        .await
    }
}
