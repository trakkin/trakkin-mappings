use std::{collections::BTreeMap, num::NonZeroUsize};

use anyhow::Result;
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, QueryBuilder};
use trakkin_mappings_index::{Connection, Index, PartlyMapped, Span};
use trakkin_mappings_language::{Coordinates, Digest, NativeRef};
use trakkin_mappings_source::{
    projection::{Outline, coordinate_label},
    registry::blocking,
    storage::{
        ObservationReader,
        catalog::{Catalog, NativeDocument},
        filters::Schema,
        with_observation_batches,
    },
};

use crate::{
    auth,
    entry::view_key,
    placement::Placement,
    places::{Entries, Place, SEPARATOR, Stretch},
    presentation::Entry,
    response::WebResult,
    search::SearchQuery,
    state::WebState,
};

const BATCH: usize = 100;

#[derive(Default, Serialize, utoipa::ToSchema)]
pub(crate) struct PartlyMappedPage {
    search_hints: Schema,
    pairs: Vec<PartlyMappedPair>,
    #[schema(required = true)]
    total: Option<i64>,
    #[schema(required = true)]
    next: Option<String>,
    #[schema(required = true)]
    error: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct PartlyMappedPair {
    #[schema(value_type = String)]
    version: Digest,
    /// How many parts of the left entry are connected to the right one.
    mapped: usize,
    left: PartlyMappedEntry,
    right: PartlyMappedEntry,
}

#[derive(Serialize, utoipa::ToSchema)]
struct PartlyMappedEntry {
    entry: Entry,
    #[serde(flatten)]
    left_over: LeftOver,
}

/// The positions of an entry that aren't connected to anything at the other source.
#[derive(Deserialize, Serialize, utoipa::ToSchema)]
struct LeftOver {
    view: String,
    count: usize,
    total: usize,
    places: Vec<Place>,
}

#[derive(Deserialize, Serialize)]
struct Details {
    mapped: usize,
    left: LeftOver,
    right: LeftOver,
}

#[derive(Deserialize, utoipa::ToSchema)]
pub(crate) struct Dismissal {
    csrf: String,
    #[schema(value_type = String)]
    version: Digest,
}

struct Side<'a> {
    reference: &'a NativeRef,
    document: Option<&'a NativeDocument>,
    placement: Placement<'a>,
}

/// Lists the pairs again. Reading the parts of every mapped entry takes minutes.
pub async fn find_partly_mapped(
    pool: &PgPool,
    database_url: &str,
    connections: NonZeroUsize,
) -> Result<usize> {
    let (catalog, index) = (Catalog::new(pool.clone()), Index::new(pool.clone()));
    let mut found = Vec::new();
    for pairs in index.pairs_mapped_by_position().await?.chunks(BATCH) {
        let mut references = pairs.as_flattened().to_vec();
        references.sort_unstable();
        references.dedup();
        let known = index.connections(&references, None).await?;
        let entries = catalog
            .lookup(&references.iter().collect::<Vec<_>>())
            .await?;
        let (url, pairs) = (database_url.to_owned(), pairs.to_vec());
        let batch = blocking(move || {
            let mut found = Vec::new();
            with_observation_batches(
                &url,
                connections,
                pairs,
                |reader, pair| Ok(compare(reader, pair, &known, &entries)),
                |pair| {
                    found.extend(pair);
                    Ok(())
                },
            )?;
            anyhow::Ok(found)
        });
        found.extend(batch.await??);
    }
    index.replace_partly_mapped(&found).await?;
    Ok(found.len())
}

#[utoipa::path(
    get, path = "/api/partly-mapped",
    operation_id = "listPartlyMapped",
    summary = "Search the mapped pairs of entries that both have positions left over",
    params(SearchQuery),
    responses(
        (status = 200, description = "Search the mapped pairs of entries that both have positions left over", body = PartlyMappedPage),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn partly_mapped(
    State(app): State<WebState>,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> WebResult<Json<PartlyMappedPage>> {
    let user = auth::account(&app, &headers).await?;
    let (search_hints, search) = query.prepare(&app, Vec::new()).await?;
    let mut page = PartlyMappedPage {
        search_hints,
        ..PartlyMappedPage::default()
    };
    let search = match search {
        Ok(search) => search,
        Err(message) => {
            page.error = Some(message);
            return Ok(Json(page));
        }
    };
    let open = |sql: &mut QueryBuilder<Postgres>| {
        if let Some(user) = &user {
            sql.push(" AND NOT EXISTS (SELECT 1 FROM mappings_web.dismissal d WHERE d.account = ")
                .push_bind(user.id)
                .push(" AND d.version = pair.version)");
        }
    };
    let start = query.cursor()?.unwrap_or(0);
    let pairs = async {
        let pairs = app
            .index
            .partly_mapped::<Details>(&search, open, start, query.size());
        Ok(pairs.await?)
    };
    match query.run("partly-mapped", pairs).await? {
        Ok(found) => {
            let references = found
                .pairs
                .iter()
                .flat_map(|pair| [&pair.left, &pair.right])
                .collect::<Vec<_>>();
            let entries = app.catalog.lookup(&references).await?;
            page.total = Some(found.total);
            page.next = found.next.map(|next| next.to_string());
            page.pairs = found
                .pairs
                .into_iter()
                .map(|pair| {
                    let entry = |reference, left_over| PartlyMappedEntry {
                        entry: Entry::resolve(reference, &entries),
                        left_over,
                    };
                    PartlyMappedPair {
                        version: pair.version,
                        mapped: pair.details.mapped,
                        left: entry(&pair.left, pair.details.left),
                        right: entry(&pair.right, pair.details.right),
                    }
                })
                .collect();
        }
        Err(message) => page.error = Some(message),
    }
    Ok(Json(page))
}

#[utoipa::path(
    post, path = "/api/partly-mapped",
    operation_id = "dismissPartlyMapped",
    summary = "Hide a pair until other positions are left over",
    request_body = Dismissal,
    responses(
        (status = 204, description = "Pair hidden"),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn dismiss(
    State(app): State<WebState>,
    headers: HeaderMap,
    Json(form): Json<Dismissal>,
) -> WebResult<StatusCode> {
    let account = auth::required(&app, &headers).await?;
    auth::check_csrf(&account, &form.csrf)?;
    sqlx::query(
        "INSERT INTO mappings_web.dismissal (account, version) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(account.id)
    .bind(form.version.to_string())
    .execute(&app.pool)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn compare(
    reader: &mut ObservationReader<'_>,
    [left, right]: [NativeRef; 2],
    connections: &BTreeMap<NativeRef, Vec<Connection>>,
    entries: &Entries,
) -> Option<PartlyMapped<Details>> {
    let compared = BTreeMap::new();
    let mut side = |reference, other| {
        let known = &connections[reference];
        let outline = Outline::read(reader, reference, usual_view(known, other).as_ref()).ok()?;
        if outline.incomplete {
            return None;
        }
        let mut placement = Placement::new(outline, entries, &compared);
        for connection in known {
            placement.place(connection);
        }
        placement.outline.sort();
        let side = Side {
            reference,
            document: entries.get(reference)?.document.as_ref(),
            placement,
        };
        let left_over = side.left_over(other.namespace());
        (left_over.count > 0).then_some((side, left_over))
    };
    let (own, here) = side(&left, &right)?;
    let (_, there) = side(&right, &left)?;
    let inputs = (&left, &right, &here.places, &there.places);
    let version = Digest::of_bytes(&serde_json::to_vec(&inputs).expect("places serialize"));
    let details = Details {
        mapped: own.mapped(&right),
        left: here,
        right: there,
    };
    Some(PartlyMapped {
        left,
        right,
        version,
        details,
    })
}

/// The view that most of the mappings between two entries use.
fn usual_view(connections: &[Connection], other: &NativeRef) -> Option<Coordinates> {
    let mut views = BTreeMap::<_, usize>::new();
    for connection in connections {
        if connection.reference != *other || connection.via.is_some() {
            continue;
        }
        let here = match &connection.span {
            Span::Positional(fragment) => std::slice::from_ref(&fragment.origin),
            Span::Collective { here, .. } => here,
        };
        for stretch in here.iter().filter_map(Stretch::new) {
            *views.entry(stretch.view).or_default() += 1;
        }
    }
    let usual = views.into_iter().max_by_key(|(_, uses)| *uses);
    usual.map(|(view, _)| view)
}

impl Side<'_> {
    fn mapped(&self, other: &NativeRef) -> usize {
        let parts = &self.placement.outline.parts;
        (0..parts.len())
            .filter(|&part| parts[part].parts.is_empty())
            .filter(|&part| self.placement.leads(part, |to| to == other))
            .count()
    }

    fn left_over(&self, source: &str) -> LeftOver {
        let outline = &self.placement.outline;
        let roots = outline.roots();
        let regular = roots.iter().flat_map(|&part| self.regular(part));
        let open = |part| !self.placement.leads(part, |to| to.namespace() == source);
        let (left, covered): (Vec<_>, Vec<_>) = regular.partition(|&part| open(part));
        LeftOver {
            view: view_key(&outline.view),
            count: left.len(),
            total: left.len() + covered.len(),
            places: self.places(&roots, &[], &open),
        }
    }

    fn regular(&self, part: usize) -> Vec<usize> {
        let known = &self.placement.outline.parts[part];
        let within = known.parts.iter().flat_map(|&part| self.regular(part));
        known
            .regular
            .then_some(part)
            .into_iter()
            .chain(within)
            .collect()
    }

    /// Names the part around the open positions when all of its positions are.
    fn places(
        &self,
        parts: &[usize],
        within: &[String],
        open: &impl Fn(usize) -> bool,
    ) -> Vec<Place> {
        let mut places = Vec::<Place>::new();
        for &part in parts {
            let known = &self.placement.outline.parts[part];
            let dimension = known.dimension.as_str();
            let regular = self.regular(part);
            let found = if regular.is_empty() {
                Vec::new()
            } else if regular.into_iter().all(open) {
                vec![Place::within(
                    within.join(SEPARATOR),
                    self.reference,
                    self.document,
                    dimension,
                    known.value.clone(),
                    Some(known.value.clone()),
                )]
            } else {
                let label = coordinate_label(self.reference, dimension, &known.value);
                self.places(&known.parts, &[within, &[label]].concat(), open)
            };
            for place in found {
                match places.last_mut() {
                    Some(previous) if place.follows(previous) => previous.last = place.last,
                    _ => places.push(place),
                }
            }
        }
        places
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use trakkin_mappings_source::testing::publish_source;

    use super::*;
    use crate::testing::corpus::serve;

    const MAPPINGS: &[&str] = &[
        "example.left://item/1 :: episode(episode=1..2)
        <=> example.right://item/3 :: episode(episode=1..2, order=official, season=1)\n",
        "example.left://item/2 <=> example.right://item/3\n",
        "example.left://item/4 :: episode(episode=1..2)
        <=> example.right://item/3 :: episode(episode=1..2, order=official, season=2)\n",
    ];

    fn publish(url: &str) {
        let shows = [(1, 6), (2, 3), (4, 2)].map(|(id, episodes)| {
            let show = json!({"id": id, "kind": "show", "title": "Sky", "episodes": episodes});
            (format!("item:{id}"), show)
        });
        let shows = shows
            .iter()
            .map(|(key, show)| (key.as_str(), show.clone(), json!({})))
            .collect::<Vec<_>>();
        publish_source(url, "example.left", &["item"], &shows);
        let season = |id: u64, number: u64, episodes: u64| {
            let episodes = (1..=episodes).map(|number| json!({"number": number}));
            json!({"id": id, "kind": "part", "number": number, "episodes": episodes.collect::<Vec<_>>()})
        };
        let inside = json!({"parent": "item:3"});
        publish_source(
            url,
            "example.right",
            &["item", "part"],
            &[
                (
                    "item:3",
                    json!({"id": 3, "kind": "series", "title": "Sky", "parts": [5, 6, 7, 8, 9]}),
                    json!({}),
                ),
                ("part:5", season(5, 0, 2), inside.clone()),
                ("part:6", season(6, 1, 3), inside.clone()),
                ("part:7", season(7, 2, 2), inside.clone()),
                ("part:8", season(8, 3, 1), inside.clone()),
                ("part:9", season(9, 4, 2), inside),
            ],
        );
    }

    #[test]
    fn pairs_with_positions_left_over_on_both_sides_are_listed() {
        serve(publish, Some(MAPPINGS), async |app| {
            let list = async || {
                let query = Query(SearchQuery::default());
                let page = partly_mapped(State(app.clone()), HeaderMap::new(), query).await;
                serde_json::to_value(page.unwrap().0).unwrap()
            };
            sqlx::migrate!().run(&app.pool).await.unwrap();
            assert_eq!(list().await["total"], 0);

            let readers = NonZeroUsize::new(2).unwrap();
            let found = find_partly_mapped(&app.pool, &app.database_url, readers).await;
            assert_eq!(found.unwrap(), 1);
            let page = list().await;
            assert_eq!(page["total"], 1);
            let pair = &page["pairs"][0];
            assert_eq!(pair["mapped"], 2);
            let side = |side: &Value| {
                json!([
                    side["entry"]["reference"],
                    side["view"],
                    side["count"],
                    side["total"],
                    side["places"]
                ])
            };
            assert_eq!(
                side(&pair["left"]),
                json!(["example.left://item/1", "", 4, 6, [
                    {"within": "", "unit": "", "first": "3", "last": "6"}
                ]])
            );
            assert_eq!(
                side(&pair["right"]),
                json!(["example.right://item/3", "official", 4, 8, [
                    {"within": "Season 1", "unit": "", "first": "3", "last": "3"},
                    {"within": "", "unit": "Season", "first": "3", "last": "4"}
                ]])
            );
        });
    }
}
