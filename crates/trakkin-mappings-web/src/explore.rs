use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_corpus::Commit;
use trakkin_mappings_index::{Browse, MappingCoverage};
use trakkin_mappings_language::{Digest, Meaning, NativeRef};
use trakkin_mappings_source::{
    registry::{Attribution, definition},
    storage::{
        filters::{Filters, Schema},
        native_search::NativeSearch,
    },
};

use crate::{
    author::ComposeQuery,
    presentation::{
        Correspondence, Entry, Row, RowContent, SEGMENT_PAGE_SIZE, correspondence, enrich_mappings,
    },
    record::parse_record,
    response::{WebError, WebResult, index_error},
    search::{Table, TableSearch, digest_cursor, native_cursor, page_size, timed},
    state::{App, WebState},
};

#[derive(Default, Eq, PartialEq, Deserialize, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
enum Context {
    #[default]
    Mappings,
    Catalog,
}

#[derive(Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct Search {
    #[serde(default)]
    #[param(required = false)]
    q: String,
    #[serde(default)]
    #[param(required = false)]
    filter: String,
    #[serde(default)]
    #[param(required = false)]
    context: Context,
    #[serde(default)]
    #[param(required = false)]
    cursor: String,
    #[param(value_type = Option<String>)]
    revision: Option<Commit>,
    limit: Option<u32>,
    #[serde(default)]
    #[param(required = false)]
    offset: usize,
    #[param(value_type = Option<String>)]
    reference: Option<NativeRef>,
    structure: Option<bool>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Explore {
    context: Context,
    search_hints: Schema,
    rows: Vec<Row>,
    #[schema(required = true)]
    total: Option<i64>,
    selected: String,
    inspector: Inspector,
    back: String,
    #[schema(required = true)]
    coverage: Option<BTreeMap<String, &'static str>>,
    #[schema(required = true)]
    next: Option<String>,
    #[schema(required = true)]
    visible: Option<String>,
    #[schema(required = true)]
    error: Option<String>,
}

#[derive(Default, Serialize, utoipa::ToSchema)]
struct Inspector {
    #[schema(required = true)]
    entity: Option<Entity>,
    #[schema(required = true)]
    mapping: Option<Correspondence>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Entity {
    media: Entry,
    state: &'static str,
    targets: Vec<String>,
    metadata: Vec<(String, String)>,
    related: Vec<Row>,
    #[schema(required = true)]
    children: Option<Vec<Row>>,
    mappings: Vec<Row>,
    #[schema(required = true)]
    more: Option<String>,
    #[schema(required = true)]
    compose: Option<ComposeQuery>,
}

#[derive(Default)]
struct Results {
    rows: Vec<Row>,
    total: Option<i64>,
    next: Option<String>,
    error: Option<String>,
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
    published: bool,
    items: i64,
    mappings: i64,
    #[schema(required = true)]
    icon_url: Option<&'static str>,
    #[schema(required = true)]
    attribution: Option<Attribution>,
}

impl Context {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Mappings => "mappings",
            Self::Catalog => "catalog",
        }
    }
}

#[utoipa::path(
    get, path = "/api/explore",
    operation_id = "explore",
    summary = "Search indexed mappings or catalog entries",
    params(Search),
    responses(
        (status = 200, description = "Search indexed mappings or catalog entries", body = Explore),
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
    get, path = "/api/entity",
    operation_id = "getEntity",
    summary = "Inspect a catalog entry alongside its search results",
    params(Search),
    responses(
        (status = 200, description = "Inspect a catalog entry alongside its search results", body = Explore),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn entity(
    State(app): State<WebState>,
    Query(search): Query<Search>,
) -> WebResult<Json<Explore>> {
    if search.reference.is_none() {
        return Err(WebError::bad("A native reference is required."));
    }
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
        let mut params = vec![("context", self.context.as_str())];
        if !self.q.is_empty() {
            params.push(("q", &self.q));
        }
        if !self.filter.is_empty() {
            params.push(("filter", &self.filter));
        }
        if !self.cursor.is_empty() {
            params.push(("cursor", &self.cursor));
        }
        if self.context == Context::Mappings
            && let Some(revision) = visible
        {
            params.push(("revision", revision.as_str()));
        }
        params
    }

    async fn results(
        &self,
        app: &App,
        visible: Option<&Commit>,
        sources: &[String],
        term: &str,
        filters: Filters,
        params: &[(&str, &str)],
    ) -> WebResult<Results> {
        let limit = page_size(self.limit);
        let mut results = Results::default();
        if self.context == Context::Mappings {
            let Some(revision) = visible else {
                return Ok(results);
            };
            let after = digest_cursor(&self.cursor)?;
            match timed(
                self.context.as_str(),
                term,
                &self.filter,
                &self.cursor,
                app.index.browse(
                    &Browse {
                        expected: Some(self.revision.as_ref().unwrap_or(revision)),
                        after: after.as_ref(),
                        query: term,
                        filters,
                        public_sources: sources,
                        ..Default::default()
                    },
                    limit,
                ),
            )
            .await
            {
                Ok(page) => {
                    results.rows = page
                        .rows
                        .into_iter()
                        .map(|row| Row::mapping(row, &app.public_url, params))
                        .collect();
                    enrich_mappings(app, results.rows.iter_mut().map(|row| &mut row.content))
                        .await?;
                    results.next = page.next.map(|id| id.to_string());
                }
                Err(trakkin_mappings_index::Error::Invalid(message)) => {
                    results.error = Some(message)
                }
                Err(trakkin_mappings_index::Error::Database(cause)) if query_cancelled(&cause) => {
                    results.error = Some("The mappings search didn't respond in time. Try again or narrow your search.".into());
                }
                Err(cause) => return Err(index_error(cause)),
            }
        } else {
            let query = NativeSearch::plain(term).with_filters(filters);
            let after = native_cursor(&self.cursor)?;
            match timed(
                self.context.as_str(),
                term,
                &self.filter,
                &self.cursor,
                app.catalog.search_page(&query, after.as_ref(), limit),
            )
            .await
            {
                Ok(page) => {
                    results.total = page.total;
                    results.rows = page
                        .records
                        .iter()
                        .map(|doc| {
                            let mut params = params.to_vec();
                            params.push(("reference", doc.reference.as_str()));
                            Row::native(doc, app.public_url.href("/entity", &params))
                        })
                        .collect();
                    results.next = page.next.as_ref().map(serde_json::to_string).transpose()?;
                }
                Err(cause)
                    if cause
                        .downcast_ref::<sqlx::Error>()
                        .is_some_and(query_cancelled) =>
                {
                    results.error = Some(
                        "The catalog didn't respond in time. Try again or narrow your search."
                            .into(),
                    );
                }
                Err(cause) => return Err(cause.into()),
            }
        }
        Ok(results)
    }
}

async fn page(app: WebState, mut search: Search, id: Option<Digest>) -> WebResult<Json<Explore>> {
    let status = app.index.status().await?;
    let visible = status.as_ref().and_then(|s| s.visible.clone());
    if id.is_some() {
        search.context = Context::Mappings;
    } else if search.reference.is_some() {
        search.context = Context::Catalog;
    }
    let mappings = search.context == Context::Mappings;
    let table = if mappings {
        Table::Mappings
    } else {
        Table::Catalog
    };
    let TableSearch {
        sources,
        term,
        hints,
        filters,
    } = table.search(&app, &search.q, &search.filter).await?;
    let limit = page_size(search.limit).to_string();
    let mut params = search.params(visible.as_ref());
    params.push(("limit", &limit));
    let Results {
        rows,
        total,
        next,
        error,
    } = match filters {
        Ok(filters) => {
            search
                .results(&app, visible.as_ref(), &sources, term, filters, &params)
                .await?
        }
        Err(message) => Results {
            error: Some(message),
            ..Results::default()
        },
    };
    let coverage = match &visible {
        Some(revision) if !mappings && !rows.is_empty() => {
            let references = rows
                .iter()
                .map(|row| row.key.parse())
                .collect::<Result<Vec<NativeRef>, _>>()?;
            match app.index.mapping_coverage(revision, &references).await {
                Ok(coverage) => Some(
                    coverage
                        .into_iter()
                        .map(|(key, kind)| {
                            (
                                key,
                                match kind {
                                    MappingCoverage::Direct => "Direct",
                                    MappingCoverage::Structural => "Structural only",
                                    MappingCoverage::Review => "Needs review",
                                },
                            )
                        })
                        .collect(),
                ),
                Err(trakkin_mappings_index::Error::Conflict(_)) => None,
                Err(cause) => {
                    eprintln!("Mapping coverage unavailable: {cause:#}");
                    None
                }
            }
        }
        _ => None,
    };
    let back = app.public_url.href("/", &params);
    let next = next.map(|cursor| {
        let mut params = params.clone();
        params.retain(|(key, _)| *key != "cursor");
        params.push(("cursor", &cursor));
        app.public_url.href("/", &params)
    });

    let mut inspector = Inspector::default();
    let mut selected = String::new();
    if let Some(id) = id {
        selected = id.to_string();
        let expected = visible
            .as_ref()
            .ok_or_else(|| WebError::unavailable("No reviewed corpus is indexed."))?;
        inspector.mapping = Some(search.mapping(&app, &id, expected, &params).await?);
    } else if let Some(reference) = &search.reference {
        selected = reference.to_string();
        inspector.entity = Some(
            Entity::load(
                &app,
                reference,
                &sources,
                visible.as_ref(),
                search.structure == Some(true),
            )
            .await?,
        );
    }
    Ok(Json(Explore {
        context: search.context,
        search_hints: hints,
        total: if mappings && term.is_empty() && search.filter.is_empty() {
            status.map(|s| s.assertion_count)
        } else {
            total
        },
        rows,
        selected,
        inspector,
        back,
        coverage,
        next,
        visible: visible.map(|commit| commit.to_string()),
        error,
    }))
}

impl Search {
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
        let mut correspondence = correspondence(
            app,
            &record,
            assertion.source,
            meaning.as_ref(),
            self.offset,
        )
        .await?;
        if correspondence.remaining {
            let mut params = filters.to_vec();
            let offset = self.offset.saturating_add(SEGMENT_PAGE_SIZE).to_string();
            params.push(("offset", &offset));
            correspondence.more = Some(app.public_url.href(&format!("/mapping/{id}"), &params));
        }
        correspondence.edit = Some(ComposeQuery {
            edit: Some(id.clone()),
            ..Default::default()
        });
        correspondence.provenance = format!("{} \u{00b7} {}", assertion.path, expected);
        Ok(correspondence)
    }
}

impl Entity {
    pub(crate) async fn load(
        app: &App,
        reference: &NativeRef,
        sources: &[String],
        visible: Option<&Commit>,
        structure: bool,
    ) -> WebResult<Self> {
        let entry = app.catalog.inspect(reference).await?;
        let relations: Vec<_> = entry
            .document
            .iter()
            .flat_map(|doc| {
                doc.parent.iter().map(|parent| ("Parent", parent)).chain(
                    doc.relations
                        .iter()
                        .map(|relation| (relation.kind.as_str(), &relation.reference)),
                )
            })
            .filter(|(_, reference)| sources.iter().any(|source| source == reference.namespace()))
            .take(40)
            .collect();
        let children = if structure {
            Some(app.catalog.children(reference, 24).await?)
        } else {
            None
        };
        let related_refs: Vec<_> = relations
            .iter()
            .map(|(_, reference)| (*reference).clone())
            .chain(children.iter().flatten().cloned())
            .collect();
        let metadata = app.catalog.lookup(&related_refs).await?;
        let resolve = |reference: &NativeRef| Row {
            key: reference.to_string(),
            content: RowContent::Entry(Entry::resolve(reference, &metadata)),
            detail: String::new(),
            href: app
                .public_url
                .href("/entity", &[("reference", reference.as_str())]),
        };
        let related = relations
            .into_iter()
            .map(|(relation, reference)| {
                let mut row = resolve(reference);
                row.detail = relation.into();
                row
            })
            .collect();
        let children = children.map(|refs| refs.iter().map(resolve).collect());
        let asserted = if let Some(revision) = visible {
            Some(
                app.index
                    .browse(
                        &Browse {
                            expected: Some(revision),
                            query: reference.as_str(),
                            ..Default::default()
                        },
                        25,
                    )
                    .await
                    .map_err(index_error)?,
            )
        } else {
            None
        };
        let more = asserted.as_ref().filter(|p| p.next.is_some()).map(|_| {
            app.public_url
                .href("/", &[("context", "mappings"), ("q", reference.as_str())])
        });
        let compose = entry.document.is_some().then(|| ComposeQuery {
            root: Some(reference.clone()),
            ..Default::default()
        });
        let mut mapping_rows = asserted.map_or_else(Vec::new, |page| {
            page.rows
                .into_iter()
                .map(|row| Row::mapping(row, &app.public_url, &[]))
                .collect()
        });
        enrich_mappings(app, mapping_rows.iter_mut().map(|row| &mut row.content)).await?;
        let media = Entry::new(reference, entry.document.as_ref());
        Ok(Entity {
            media,
            state: entry.state,
            targets: entry.document.map(|doc| doc.targets).unwrap_or_default(),
            metadata: entry.metadata,
            related,
            children,
            mappings: mapping_rows,
            more,
            compose,
        })
    }
}

#[utoipa::path(
    get, path = "/api/sources",
    operation_id = "listSources",
    summary = "List ingested item counts, reviewed mapping counts and data providers",
    responses(
        (status = 200, description = "List ingested item counts, reviewed mapping counts and data providers", body = Sources),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub async fn sources(State(app): State<WebState>) -> WebResult<Json<Sources>> {
    let counts = app.index.mapping_counts().await?;
    let mappings = counts.as_ref().map(|counts| counts.total);
    let counts = counts.unwrap_or_default().by_source;
    let mut stats = app.catalog.source_stats().await?;
    for source in counts.keys() {
        stats.entry(source.clone()).or_default();
    }
    let sources = stats
        .into_iter()
        .map(|(namespace, stats)| {
            let source = definition(&namespace);
            SourceSummary {
                published: stats.published,
                items: stats.items,
                mappings: counts.get(&namespace).copied().unwrap_or_default(),
                icon_url: source.and_then(|source| source.icon_url),
                attribution: source.and_then(|source| source.attribution),
                namespace,
            }
        })
        .collect();
    Ok(Json(Sources { mappings, sources }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use trakkin_mappings_index::Index;
    use trakkin_mappings_source::{
        storage::{PostgresStore, index_native},
        testing::{Database, fixture, publish},
    };

    use trakkin_web::PublicUrl;

    use super::*;

    #[test]
    fn explore_defaults_to_mappings_and_catalog_browses_all_sources_without_a_corpus() {
        fixture::install();
        let database = Database::start();
        let url = database.url.as_str();
        for source in ["example.left", "example.right"] {
            let mut writer = PostgresStore::connect(url, source, &["item"]).unwrap();
            writer.begin().unwrap();
            let item = json!({"id": 1, "kind": "film", "title": "Sky"});
            publish(&mut writer, &[("item:1", item, json!({}))]);
            writer.finish().unwrap();
            index_native(url, source).unwrap();
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let pool = sqlx::PgPool::connect(url).await.unwrap();
                Index::install(&pool).await.unwrap();
                let public_url = PublicUrl::parse("https://mappings.trakkin.dev/preview/reader").unwrap();
                let app = WebState::new(App::new(pool, url.into(), public_url, None));
                let get = async |path: &str| {
                    let query = Query::try_from_uri(&path.parse().unwrap()).unwrap();
                    let Json(response) = explore(State(app.clone()), query).await.unwrap();
                    serde_json::to_value(response).unwrap()
                };
                let Json(summary) = sources(State(app.clone())).await.unwrap();
                assert!(summary.mappings.is_none());
                assert_eq!(summary.sources.len(), 2);
                assert_eq!(summary.sources[0].namespace, "example.left");
                assert!(summary.sources[0].published);
                assert!(summary.sources[0].icon_url.is_none());
                assert_eq!(summary.sources[0].items, 1);
                assert_eq!(summary.sources[0].mappings, 0);
                let mappings = get("/").await;
                assert_eq!(mappings["context"], "mappings");
                assert!(mappings["visible"].is_null());
                assert_eq!(mappings["rows"], json!([]));
                let catalog = get("/?context=catalog").await;
                assert_eq!(catalog["context"], "catalog");
                assert_eq!(catalog["total"], 2);
                assert_eq!(catalog["rows"][0]["key"], "example.left://item/1");
                assert_eq!(catalog["rows"][1]["key"], "example.right://item/1");
                assert!(catalog["coverage"].is_null());
                let hints = catalog["search_hints"]["fields"].as_array().unwrap();
                assert!(hints.iter().any(|field| field["name"] == "example.left.title"));
                assert!(!hints.iter().any(|field| field["name"] == "example.left.episode_count"));
                let filter = r#"{"match":"all","filters":[{"field":"namespace","op":"eq","values":["example.right"]}]}"#;
                let filtered = get(&app.public_url.href("/", &[("context", "catalog"), ("filter", filter)])).await;
                assert_eq!(filtered["rows"].as_array().unwrap().len(), 1);
                assert!(filtered["total"].is_null());
                let row = &filtered["rows"][0];
                assert!(row["href"].as_str().unwrap().starts_with("/preview/reader/entity?"));
                assert!(row["href"].as_str().unwrap().contains("filter=%7B"));
                assert!(filtered["back"].as_str().unwrap().starts_with("/preview/reader/?"));
                assert_eq!(row["content"]["entry"]["reference"], "example.right://item/1");
                sqlx::query("UPDATE ingestion.projection_cursor SET rebuilding = TRUE
                              WHERE source = 'example.left'")
                    .execute(&app.pool)
                    .await
                    .unwrap();
                assert!(get("/?context=catalog").await["total"].is_null());
            });
    }
}
