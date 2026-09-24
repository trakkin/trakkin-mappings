use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::Commit;
use trakkin_mappings_index::Browse;
use trakkin_mappings_language::{Digest, Meaning};
use trakkin_mappings_source::storage::native_search::search_term;

use crate::{
    presentation::{Correspondence, Row, SEGMENT_PAGE_SIZE, correspondence},
    record::parse_record,
    response::{WebError, WebResult, index_error},
    search::{digest_cursor, page_size},
    state::{App, WebState},
};

#[derive(Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct Search {
    #[serde(default)]
    #[param(required = false)]
    q: String,
    #[serde(default)]
    #[param(required = false)]
    cursor: String,
    #[param(value_type = Option<String>)]
    revision: Option<Commit>,
    limit: Option<u32>,
    #[serde(default)]
    #[param(required = false)]
    offset: usize,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Explore {
    rows: Vec<Row>,
    #[schema(required = true)]
    total: Option<i64>,
    selected: String,
    #[schema(required = true)]
    mapping: Option<Correspondence>,
    back: String,
    #[schema(required = true)]
    next: Option<String>,
    #[schema(required = true)]
    visible: Option<String>,
    #[schema(required = true)]
    error: Option<String>,
}

#[derive(Default)]
struct Results {
    rows: Vec<Row>,
    next: Option<String>,
    error: Option<String>,
}

#[utoipa::path(
    get, path = "/api/explore",
    operation_id = "explore",
    summary = "Search indexed mappings",
    params(Search),
    responses(
        (status = 200, description = "Search indexed mappings", body = Explore),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn explore(
    State(app): State<WebState>,
    Query(search): Query<Search>,
) -> WebResult<Json<Explore>> {
    page(app, search, None).await
}

#[utoipa::path(
    get, path = "/api/mapping/{id}",
    operation_id = "getMapping",
    summary = "Inspect a reviewed mapping at the selected revision",
    params(("id" = String, Path, description = "Assertion digest"), Search),
    responses(
        (status = 200, description = "Inspect a reviewed mapping at the selected revision", body = Explore),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn mapping(
    State(app): State<WebState>,
    Path(id): Path<Digest>,
    Query(search): Query<Search>,
) -> WebResult<Json<Explore>> {
    page(app, search, Some(id)).await
}

fn query_cancelled(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|error| error.code())
        .as_deref()
        == Some("57014")
}

impl Search {
    fn params<'a>(&'a self, visible: Option<&'a Commit>) -> Vec<(&'static str, &'a str)> {
        let mut params = Vec::new();
        if !self.q.is_empty() {
            params.push(("q", self.q.as_str()));
        }
        if !self.cursor.is_empty() {
            params.push(("cursor", &self.cursor));
        }
        if let Some(revision) = visible {
            params.push(("revision", revision.as_str()));
        }
        params
    }

    async fn results(
        &self,
        app: &App,
        visible: Option<&Commit>,
        term: &str,
        params: &[(&str, &str)],
    ) -> WebResult<Results> {
        let mut results = Results::default();
        let Some(revision) = visible else {
            return Ok(results);
        };
        let after = digest_cursor(&self.cursor)?;
        let browse = Browse {
            expected: Some(self.revision.as_ref().unwrap_or(revision)),
            after: after.as_ref(),
            query: term,
        };
        match app.index.browse(&browse, page_size(self.limit)).await {
            Ok(page) => {
                results.rows = page
                    .rows
                    .into_iter()
                    .map(|row| Row::mapping(row, &app.public_url, params))
                    .collect();
                results.next = page.next.map(|id| id.to_string());
            }
            Err(trakkin_mappings_index::Error::Invalid(message)) => results.error = Some(message),
            Err(trakkin_mappings_index::Error::Database(cause)) if query_cancelled(&cause) => {
                results.error = Some(
                    "The mappings search didn't respond in time. Try again or narrow your search."
                        .into(),
                );
            }
            Err(cause) => return Err(index_error(cause)),
        }
        Ok(results)
    }

    async fn mapping(
        &self,
        app: &App,
        id: &Digest,
        expected: &Commit,
        filters: &[(&str, &str)],
    ) -> WebResult<Correspondence> {
        let (_, assertion) = app
            .index
            .get(id, Some(expected))
            .await
            .map_err(index_error)?;
        let assertion = assertion.ok_or_else(|| {
            WebError::new(
                StatusCode::NOT_FOUND,
                "Mapping not found at the indexed revision.",
            )
        })?;
        let record = parse_record(&assertion.source)?;
        let meaning = Meaning::from_canonical_json(&assertion.payload);
        let mut correspondence =
            correspondence(&record, assertion.source, meaning.as_ref(), self.offset);
        if correspondence.remaining {
            let mut params = filters.to_vec();
            let offset = self.offset.saturating_add(SEGMENT_PAGE_SIZE).to_string();
            params.push(("offset", &offset));
            correspondence.more = Some(app.public_url.href(&format!("/mapping/{id}"), &params));
        }
        correspondence.provenance = format!("{} \u{00b7} {}", assertion.path, expected);
        Ok(correspondence)
    }
}

async fn page(app: WebState, search: Search, id: Option<Digest>) -> WebResult<Json<Explore>> {
    let status = app.index.status().await?;
    let visible = status.as_ref().and_then(|s| s.visible.clone());
    let term = search_term(&search.q).map_err(WebError::bad)?;
    let limit = page_size(search.limit).to_string();
    let mut params = search.params(visible.as_ref());
    params.push(("limit", &limit));
    let Results { rows, next, error } = search
        .results(&app, visible.as_ref(), term, &params)
        .await?;
    let back = app.public_url.href("/", &params);
    let next = next.map(|cursor| {
        let mut params = params.clone();
        params.retain(|(key, _)| *key != "cursor");
        params.push(("cursor", &cursor));
        app.public_url.href("/", &params)
    });

    let mut mapping = None;
    if let Some(id) = &id {
        let expected = visible
            .as_ref()
            .ok_or_else(|| WebError::unavailable("No reviewed corpus is indexed."))?;
        mapping = Some(search.mapping(&app, id, expected, &params).await?);
    }
    Ok(Json(Explore {
        total: if term.is_empty() {
            status.map(|s| s.assertion_count)
        } else {
            None
        },
        rows,
        selected: id.map(|id| id.to_string()).unwrap_or_default(),
        mapping,
        back,
        next,
        visible: visible.map(|commit| commit.to_string()),
        error,
    }))
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_index::Index;
    use trakkin_mappings_source::testing::Database;

    use trakkin_web::PublicUrl;

    use super::*;

    #[test]
    fn explore_is_empty_without_a_corpus() {
        let database = Database::start();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let pool = sqlx::PgPool::connect(database.url.as_str()).await.unwrap();
                Index::install(&pool).await.unwrap();
                let public_url =
                    PublicUrl::parse("https://mappings.trakkin.dev/preview/reader").unwrap();
                let app = WebState::new(App::new(pool, public_url));
                let search = Search {
                    q: "example.left://item/1".into(),
                    ..Search::default()
                };
                let Json(response) = page(app.clone(), search, None).await.unwrap();
                assert!(response.visible.is_none());
                assert!(response.rows.is_empty());
                assert!(response.back.starts_with("/preview/reader/?q=example.left"));
                let id = Digest::of_bytes(b"missing");
                assert!(page(app, Search::default(), Some(id)).await.is_err());
            });
    }
}
