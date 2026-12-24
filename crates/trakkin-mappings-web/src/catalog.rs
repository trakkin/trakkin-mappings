use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Query, State},
};
use serde::Serialize;
use trakkin_mappings_index::MappingCounts;
use trakkin_mappings_source::{
    registry::{Attribution, definition},
    storage::filters::Schema,
};

use crate::{
    presentation::Entry,
    response::WebResult,
    search::SearchQuery,
    state::{App, WebState},
};

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Catalog {
    search_hints: Schema,
    entries: Vec<CatalogEntry>,
    #[schema(required = true)]
    total: Option<i64>,
    #[schema(required = true)]
    next: Option<String>,
    indexed: bool,
    #[schema(required = true)]
    error: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct CatalogEntry {
    #[serde(flatten)]
    entry: Entry,
    has_parts: bool,
    mapped: Vec<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Sources {
    #[schema(required = true)]
    mappings: Option<i64>,
    sources: Vec<SourceSummary>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct SourceSummary {
    namespace: String,
    entries: i64,
    mappings: i64,
    types: Vec<TypeSummary>,
    #[schema(required = true)]
    icon_url: Option<&'static str>,
    #[schema(required = true)]
    attribution: Option<Attribution>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct TypeSummary {
    label: String,
    entries: i64,
    mapped: BTreeMap<String, i64>,
}

#[utoipa::path(
    get, path = "/api/entries",
    operation_id = "listEntries",
    summary = "Search catalog entries",
    params(SearchQuery),
    responses(
        (status = 200, description = "Search catalog entries", body = Catalog),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn entries(
    State(app): State<WebState>,
    Query(query): Query<SearchQuery>,
) -> WebResult<Json<Catalog>> {
    let (search_hints, search) = query.prepare(&app, Vec::new()).await?;
    let found = match search {
        Ok(search) => {
            let page = app.catalog.search(&search, query.cursor()?, query.size());
            query.run("entries", page).await?
        }
        Err(message) => Err(message),
    };
    let (page, error) = match found {
        Ok(page) => (page, None),
        Err(message) => (Default::default(), Some(message)),
    };
    let references = page
        .entries
        .iter()
        .map(|document| document.reference.clone())
        .collect::<Vec<_>>();
    let mut mapped = app.index.mapped_sources(&references).await?;
    let entries = page
        .entries
        .iter()
        .map(|document| CatalogEntry {
            entry: Entry::matching(document, query.term()),
            has_parts: !document.targets.is_empty(),
            mapped: mapped
                .remove(document.reference.as_str())
                .unwrap_or_default(),
        })
        .collect();
    Ok(Json(Catalog {
        search_hints,
        entries,
        total: page.total,
        next: page.next.map(|cursor| cursor.to_string()),
        indexed: app.visible_revision().await?.is_some(),
        error,
    }))
}

#[utoipa::path(
    get, path = "/api/sources",
    operation_id = "listSources",
    summary = "Count each source's entries, and those mapped to other sources",
    responses(
        (status = 200, description = "Count each source's entries, and those mapped to other sources", body = Sources),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn sources(State(app): State<WebState>) -> WebResult<Json<Sources>> {
    let counts = app.index.mapping_counts().await?;
    let mappings = counts.as_ref().map(|counts| counts.total);
    let MappingCounts { by_source, .. } = counts.unwrap_or_default();
    let sources = coverage(&app)
        .await?
        .into_iter()
        .map(|(namespace, types)| {
            let source = definition(&namespace);
            SourceSummary {
                entries: types.iter().map(|summary| summary.entries).sum(),
                mappings: by_source.get(&namespace).copied().unwrap_or_default(),
                icon_url: source.and_then(|source| source.icon_url),
                attribution: source.and_then(|source| source.attribution),
                types,
                namespace,
            }
        })
        .collect();
    Ok(Json(Sources { mappings, sources }))
}

async fn coverage(app: &App) -> WebResult<BTreeMap<String, Vec<TypeSummary>>> {
    let mut mapped = BTreeMap::<_, BTreeMap<_, _>>::new();
    for count in app.index.coverage().await? {
        mapped
            .entry((count.source, count.r#type))
            .or_default()
            .insert(count.other, count.entries);
    }
    Ok(app
        .catalog
        .entry_counts()
        .await?
        .into_iter()
        .map(|(source, types)| {
            let types = types
                .into_iter()
                .map(|(label, entries)| TypeSummary {
                    mapped: mapped
                        .remove(&(source.clone(), label.clone()))
                        .unwrap_or_default(),
                    label,
                    entries,
                })
                .collect();
            (source, types)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use trakkin_mappings_source::testing::{filter_query, publish_source};
    use trakkin_web::with_query;

    use super::*;
    use crate::testing::corpus::serve;

    fn publish(url: &str) {
        for source in ["example.left", "example.right"] {
            publish_source(
                url,
                source,
                &["item"],
                &[
                    (
                        "item:1",
                        json!({"id": 1, "kind": "show", "title": "Sky", "episodes": 2}),
                        json!({}),
                    ),
                    (
                        "item:2",
                        json!({"id": 2, "kind": "film", "title": "Sea"}),
                        json!({}),
                    ),
                ],
            );
        }
    }

    async fn list(app: &WebState, query: &[(&str, &str)]) -> Catalog {
        let uri = with_query("/".into(), query).parse().unwrap();
        let Json(page) = entries(State(app.clone()), Query::try_from_uri(&uri).unwrap())
            .await
            .unwrap();
        assert_eq!(page.error, None);
        page
    }

    fn found(page: &Catalog) -> Vec<&str> {
        page.entries
            .iter()
            .map(|found| found.entry.reference.as_str())
            .collect()
    }

    #[test]
    fn entries_show_which_sources_they_are_mapped_to() {
        let mapping = "example.left://item/1 :: episode(episode=1) \
             <=> example.right://item/1 :: episode(episode=2)\n";
        serve(publish, Some(&[mapping]), async |app| {
            let page = list(&app, &[("source", "example.left")]).await;
            assert!(page.indexed);
            let mut entries = page
                .entries
                .iter()
                .map(|found| (found.entry.title.as_str(), found.has_parts, &found.mapped))
                .collect::<Vec<_>>();
            entries.sort();
            assert_eq!(
                entries,
                [
                    ("Sea", false, &vec![]),
                    ("Sky", true, &vec!["example.right".into()])
                ]
            );
            let unmapped = list(
                &app,
                &[("source", "example.left"), ("unmapped", "example.right")],
            )
            .await;
            assert_eq!(found(&unmapped), ["example.left://item/2"]);
            let unmapped = list(&app, &[("unmapped", "any"), ("q", "sky")]).await;
            assert!(found(&unmapped).is_empty());

            app.index.count_coverage().await.unwrap();
            let Json(summary) = sources(State(app)).await.unwrap();
            assert_eq!(summary.mappings, Some(1));
            let left = &summary.sources[0];
            assert_eq!((left.entries, left.mappings), (2, 1));
            let types = left
                .types
                .iter()
                .map(|summary| (summary.label.as_str(), summary.entries, &summary.mapped))
                .collect::<Vec<_>>();
            assert_eq!(
                types,
                [
                    ("Film", 1, &BTreeMap::new()),
                    ("Show", 1, &BTreeMap::from([("example.right".into(), 1)]))
                ]
            );
        });
    }

    #[test]
    fn entries_can_be_searched_before_any_mapping_is_indexed() {
        serve(publish, None, async |app| {
            let page = list(&app, &[("limit", "3")]).await;
            assert!(!page.indexed);
            assert_eq!(page.entries.len(), 3);
            let rest = list(&app, &[("limit", "3"), ("cursor", &page.next.unwrap())]).await;
            assert_eq!((rest.entries.len(), rest.next), (1, None));
            let filter = filter_query("all", &[("example.right.title", "eq", &["Sea"])]);
            let filtered = list(&app, &[("filter", &filter)]).await;
            assert_eq!(found(&filtered), ["example.right://item/2"]);
            let Json(summary) = sources(State(app)).await.unwrap();
            assert_eq!(summary.mappings, None);
            assert_eq!(summary.sources.len(), 2);
        });
    }
}
