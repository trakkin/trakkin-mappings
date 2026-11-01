use std::collections::BTreeSet;

use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::Digest;

use super::drafts::draft;
use crate::{
    auth,
    presentation::{RowContent, enrich_mappings},
    response::WebResult,
    search::page_size,
    state::WebState,
};

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Changes {
    version: i64,
    drafts: Vec<ChangeRow>,
    draft_count: usize,
    findings: BTreeSet<String>,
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

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct ChangesQuery {
    page: Option<usize>,
    limit: Option<u32>,
    #[param(value_type = Option<String>)]
    change: Option<Digest>,
}

#[utoipa::path(
    get, path = "/api/changes",
    operation_id = "getChanges",
    summary = "List staged edits",
    params(ChangesQuery),
    responses(
        (status = 200, description = "List staged edits", body = Changes),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn changes(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<ChangesQuery>,
) -> WebResult<Json<Changes>> {
    let user = auth::required(&app, &headers).await?;
    let (version, items) = draft(&app, user.id).await?;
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
    let start = page * limit;
    let visible = &items[start..(start + limit).min(items.len())];
    let originals = visible
        .iter()
        .filter_map(|item| item.original.clone())
        .collect::<Vec<_>>();
    let sources = app.index.record_sources(&originals).await?;
    let mut drafts: Vec<ChangeRow> = Vec::with_capacity(visible.len());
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
        drafts.push(ChangeRow {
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
    enrich_mappings(&app, drafts.iter_mut().map(|draft| &mut draft.content)).await?;
    Ok(Json(Changes {
        version,
        drafts,
        draft_count: items.len(),
        findings: items
            .iter()
            .flat_map(|item| item.findings.iter().cloned())
            .collect(),
        selected: selected.map(|i| i % limit),
        back: app.public_url.href("/changes", &params),
    }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::http::StatusCode;
    use serde_json::Value;
    use trakkin_mappings_index::Index;
    use trakkin_mappings_source::testing::Database;
    use trakkin_web::PublicUrl;

    use super::*;
    use crate::{
        author::{DraftItem, save},
        github::{Api, GitHub, Repository},
        record::parse_record,
        state::App,
    };

    #[test]
    fn drafts_page_through_all_one_hundred_changes() {
        let database = Database::start();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(page(database.url.as_str()));
    }

    async fn page(url: &str) {
        let pool = sqlx::PgPool::connect(url).await.unwrap();
        Index::install(&pool).await.unwrap();
        sqlx::migrate!().run(&pool).await.unwrap();
        let session = auth::token().unwrap();
        sqlx::query(
            "INSERT INTO mappings_web.account VALUES (
                 1, 'reader-1', 'contributor', now(), now() + interval '1 hour', now()
             )",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO mappings_web.session (hash, account, csrf, token, expires_at)
             VALUES ($1, 1, 'token', 'unused', now() + interval '1 hour')",
        )
        .bind(Digest::of_bytes(session.as_bytes()).to_string())
        .execute(&pool)
        .await
        .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/preview/review", listener.local_addr().unwrap());
        let public_url = PublicUrl::parse(&base).unwrap();
        let repository = Repository::parse("trakkin/trakkin-mappings-video").unwrap();
        let github = GitHub {
            api: Api::new("http://127.0.0.1:9", repository).unwrap(),
            oauth: auth::OAuth::testing("http://127.0.0.1:9", &public_url),
            admins: auth::Admins::Repository,
        };
        let app = Arc::new(App::new(pool, url.into(), public_url, Some(github)));
        let router = crate::server::router(app.clone());
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

        let cookie = format!("trakkin_session={session}");
        let mut headers = HeaderMap::new();
        headers.insert("cookie", cookie.parse().unwrap());
        let user = auth::required(&app, &headers).await.unwrap();
        let mut edits = (1..=101)
            .map(|i| {
                let text = format!("library://episode/{i} <=> example.left://item/{i}");
                DraftItem {
                    key: parse_record(&text).unwrap().assertion_id(),
                    original: None,
                    expected: None,
                    text: Some(text),
                    findings: vec![],
                    proposal: None,
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(
            save(&app, &user, 0, edits.clone())
                .await
                .unwrap_err()
                .status(),
            StatusCode::BAD_REQUEST
        );
        edits.pop();
        save(&app, &user, 0, edits.clone()).await.unwrap();
        let client = reqwest::Client::new();
        let get = async |query: &str| {
            client
                .get(format!("{base}/api/changes?{query}"))
                .header("cookie", &cookie)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        };
        let first = get("limit=9").await;
        assert_eq!(first["draft_count"], 100);
        assert_eq!(first["drafts"].as_array().unwrap().len(), 9);
        let last = get("page=11&limit=9").await;
        assert_eq!(last["drafts"].as_array().unwrap().len(), 1);
        assert_eq!(last["drafts"][0]["key"], edits[99].key.to_string());
        let selected = get(&format!("limit=9&change={}", edits[99].key)).await;
        assert_eq!(selected["selected"], 0);
        assert_eq!(selected["drafts"], last["drafts"]);
        server.abort();
    }
}
