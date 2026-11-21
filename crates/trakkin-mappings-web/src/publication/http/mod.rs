mod diff;

use std::collections::BTreeSet;

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::Digest;

use self::diff::PatchDiff;
use super::{build_preview, github, submissions};
use crate::{
    auth, author,
    github::noreply,
    presentation::{RowContent, enrich_mappings},
    response::WebResult,
    search::page_size,
    state::{App, WebState},
};

#[derive(Default, Serialize, utoipa::ToSchema)]
pub(crate) struct Changes {
    version: i64,
    drafts: Vec<ChangeRow>,
    draft_count: usize,
    #[schema(required = true)]
    next: Option<String>,
    findings: BTreeSet<String>,
    contributions: Vec<submissions::Contribution>,
    #[schema(required = true)]
    editing: Option<Revision>,
    #[schema(required = true)]
    preview: Option<PatchPreview>,
    #[schema(required = true)]
    error: Option<String>,
    show_submitted: bool,
    #[schema(required = true)]
    selected: Option<usize>,
    back: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Revision {
    id: i64,
    pull_number: i64,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ChangeRow {
    #[schema(value_type = String)]
    key: Digest,
    action: &'static str,
    content: RowContent,
    #[schema(required = true)]
    before: Option<String>,
    #[schema(required = true)]
    after: Option<String>,
    href: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Agreement {
    title: String,
    url: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct PatchPreview {
    repository: String,
    author_email: String,
    #[schema(required = true)]
    agreement: Option<Agreement>,
    base_branch: String,
    revision: String,
    token: String,
    diff: PatchDiff,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ChangesQuery {
    preview: Option<bool>,
    submitted: Option<bool>,
    page: Option<usize>,
    cursor: Option<i64>,
    limit: Option<u32>,
    file: Option<usize>,
    #[param(value_type = Option<String>)]
    change: Option<Digest>,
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

#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manage {
    csrf: String,
    id: i64,
    version: i64,
    action: submissions::Action,
}

#[utoipa::path(
    get, path = "/api/changes",
    operation_id = "getChanges",
    summary = "List staged edits, preview a patch or view submitted contributions",
    params(ChangesQuery),
    responses(
        (status = 200, description = "List staged edits, preview a patch or view submitted contributions", body = Changes),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn changes(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<ChangesQuery>,
) -> WebResult<Json<Changes>> {
    let user = auth::required(&app, &headers).await?;
    let limit = page_size(query.limit);
    if query.submitted == Some(true) {
        return submitted(&app, user.id, query.cursor, limit).await;
    }

    let (version, items) = author::draft(&app, user.id).await?;
    let limit = limit as usize;
    let selected = query
        .change
        .as_ref()
        .and_then(|key| items.iter().position(|item| &item.key == key));
    let last = items.len().saturating_sub(1) / limit;
    let page = selected.map_or_else(|| query.page.unwrap_or_default().min(last), |i| i / limit);
    let limit_param = limit.to_string();
    let page_param = page.to_string();
    let params = [
        ("limit", limit_param.as_str()),
        ("page", page_param.as_str()),
    ];
    let editing = submissions::editing(&app.pool, user.id, version).await?;
    let mut view = Changes {
        version,
        draft_count: items.len(),
        back: app.public_url.href("/changes", &params),
        findings: items
            .iter()
            .flat_map(|item| item.findings.iter().cloned())
            .collect(),
        editing: editing.as_ref().map(|entry| Revision {
            id: entry.id,
            pull_number: entry.pull_number,
        }),
        ..Changes::default()
    };
    if query.preview == Some(true) && !items.is_empty() {
        match preview(&app, &user, &items, editing.as_ref(), query.file).await {
            Ok(patch) => {
                view.preview = Some(patch);
                return Ok(Json(view));
            }
            Err(error) => view.error = Some(error.into_message()),
        }
    }

    view.selected = selected.map(|i| i % limit);
    let start = page * limit;
    let visible = &items[start..(start + limit).min(items.len())];
    let originals = visible
        .iter()
        .filter_map(|item| item.original.clone())
        .collect::<Vec<_>>();
    let sources = app.index.record_sources(&originals).await?;
    for item in visible {
        let before = item
            .original
            .as_ref()
            .and_then(|id| sources.get(id))
            .cloned();
        let record = item
            .text
            .as_ref()
            .or(before.as_ref())
            .cloned()
            .unwrap_or_else(|| item.key.to_string());
        let key = item.key.to_string();
        let params = [params.as_slice(), &[("change", &key)]].concat();
        let href = app.public_url.href("/changes", &params);
        view.drafts.push(ChangeRow {
            key: item.key.clone(),
            action: match (&item.original, &item.text) {
                (None, _) => "Added",
                (_, None) => "Removed",
                _ => "Corrected",
            },
            content: RowContent::mapping(record),
            before,
            after: item.text.clone(),
            href,
        });
    }
    enrich_mappings(&app, view.drafts.iter_mut().map(|draft| &mut draft.content)).await?;
    Ok(Json(view))
}

async fn submitted(
    app: &App,
    account: i64,
    cursor: Option<i64>,
    limit: u32,
) -> WebResult<Json<Changes>> {
    let mut contributions = submissions::by_author(&app.pool, account, cursor, limit + 1).await?;
    let limit_param = limit.to_string();
    let link = |cursor: Option<i64>| {
        let mut params = vec![("submitted", "true"), ("limit", &limit_param)];
        let cursor = cursor.map(|n| n.to_string());
        if let Some(key) = &cursor {
            params.push(("cursor", key));
        }
        app.public_url.href("/changes", &params)
    };
    let next = (contributions.len() > limit as usize)
        .then(|| link(Some(contributions[limit as usize - 1].version)));
    contributions.truncate(limit as usize);
    Ok(Json(Changes {
        show_submitted: true,
        back: link(cursor),
        contributions,
        next,
        ..Changes::default()
    }))
}

async fn preview(
    app: &App,
    user: &auth::Account,
    items: &[author::DraftItem],
    editing: Option<&submissions::Editing>,
    selected: Option<usize>,
) -> WebResult<PatchPreview> {
    let preview = build_preview(app, items, editing).await?;
    Ok(PatchPreview {
        repository: github(app)?.api.repository.to_string(),
        author_email: noreply(user.id, &user.login),
        agreement: preview.agreement.map(|agreement| Agreement {
            title: agreement.title,
            url: agreement.url,
        }),
        base_branch: preview.base_branch,
        revision: preview.revision.to_string(),
        token: preview.digest.to_string(),
        diff: tokio::task::spawn_blocking(move || PatchDiff::new(preview.files, selected)).await?,
    })
}

#[utoipa::path(
    post, path = "/api/changes/submit",
    operation_id = "submitDraft",
    summary = "Submit a pull request or publish the preview directly as an administrator",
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

#[utoipa::path(
    post, path = "/api/changes/manage",
    operation_id = "manageContribution",
    summary = "Edit, withdraw or synchronize your GitHub pull request",
    request_body = Manage,
    responses(
        (status = 204, description = "Contribution updated"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn manage(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Manage>,
) -> WebResult<StatusCode> {
    let user = auth::required(&app, &headers).await?;
    auth::check_csrf(&user, &form.csrf)?;
    submissions::manage(&app, user.id, form.id, form.version, form.action).await?;
    Ok(StatusCode::NO_CONTENT)
}
