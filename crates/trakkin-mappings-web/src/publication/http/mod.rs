mod diff;

use std::collections::BTreeSet;

use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::Digest;

use self::diff::PatchDiff;
use super::{build_preview, github};
use crate::{
    auth, author,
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
    findings: BTreeSet<String>,
    #[schema(required = true)]
    preview: Option<PatchPreview>,
    #[schema(required = true)]
    error: Option<String>,
    #[schema(required = true)]
    selected: Option<usize>,
    back: String,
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
struct PatchPreview {
    repository: String,
    base_branch: String,
    revision: String,
    diff: PatchDiff,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ChangesQuery {
    preview: Option<bool>,
    page: Option<usize>,
    limit: Option<u32>,
    #[param(value_type = Option<String>)]
    change: Option<Digest>,
}

#[utoipa::path(
    get, path = "/api/changes",
    operation_id = "getChanges",
    summary = "List staged edits or preview their patch",
    params(ChangesQuery),
    responses(
        (status = 200, description = "List staged edits or preview their patch", body = Changes),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn changes(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<ChangesQuery>,
) -> WebResult<Json<Changes>> {
    let user = auth::required(&app, &headers).await?;
    let (version, items) = author::draft(&app, user.id).await?;
    let limit = page_size(query.limit) as usize;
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
    let mut view = Changes {
        version,
        draft_count: items.len(),
        back: app.public_url.href("/changes", &params),
        findings: items
            .iter()
            .flat_map(|item| item.findings.iter().cloned())
            .collect(),
        ..Changes::default()
    };
    if query.preview == Some(true) && !items.is_empty() {
        match preview(&app, &items).await {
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

async fn preview(app: &App, items: &[author::DraftItem]) -> WebResult<PatchPreview> {
    let preview = build_preview(app, items).await?;
    Ok(PatchPreview {
        repository: github(app)?.api.repository.to_string(),
        base_branch: preview.base_branch,
        revision: preview.revision.to_string(),
        diff: tokio::task::spawn_blocking(move || PatchDiff::new(preview.files)).await?,
    })
}
