use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::Commit;
use trakkin_mappings_index::{Browse, search_term};

use crate::{
    presentation::Row,
    response::{WebResult, index_error},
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
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Explore {
    rows: Vec<Row>,
    #[schema(required = true)]
    total: Option<i64>,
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
    let status = app.index.status().await?;
    let visible = status.as_ref().and_then(|s| s.visible.clone());
    let term = search_term(&search.q).map_err(index_error)?;
    let limit = page_size(search.limit).to_string();
    let mut params = search.params(visible.as_ref());
    params.push(("limit", &limit));
    let Results { rows, next, error } = search.results(&app, visible.as_ref(), term).await?;
    let back = app.public_url.href("/", &params);
    let next = next.map(|cursor| {
        let mut params = params.clone();
        params.retain(|(key, _)| *key != "cursor");
        params.push(("cursor", &cursor));
        app.public_url.href("/", &params)
    });

    Ok(Json(Explore {
        total: if term.is_empty() {
            status.map(|s| s.assertion_count)
        } else {
            None
        },
        rows,
        back,
        next,
        visible: visible.map(|commit| commit.to_string()),
        error,
    }))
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

    async fn results(&self, app: &App, visible: Option<&Commit>, term: &str) -> WebResult<Results> {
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
                results.rows = page.rows.into_iter().map(Row::mapping).collect();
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
}

#[cfg(test)]
mod tests {
    use trakkin_mappings_index::{Index, testing::Database};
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
                let Json(response) = explore(State(app), Query(search)).await.unwrap();
                assert!(response.visible.is_none());
                assert!(response.rows.is_empty());
                assert!(response.back.starts_with("/preview/reader/?q=example.left"));
            });
    }
}
