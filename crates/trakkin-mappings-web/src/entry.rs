use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    slice,
};

use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{Coordinates, NativeRef};
use trakkin_mappings_source::{
    projection::{Outline, coordinate_label},
    storage::with_observations,
};

use crate::{
    author::ComposeQuery,
    placement::{EntryConnection, PartConnection, Placement},
    places::{targets, unit},
    presentation::Entry,
    response::{WebError, WebResult, index_error},
    state::{App, WebState},
};

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct EntryQuery {
    #[param(value_type = String)]
    reference: NativeRef,
    view: Option<String>,
    /// Adds the titles and dates of the positions at this source.
    compare: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct EntryDetails {
    entry: Entry,
    state: &'static str,
    #[schema(required = true)]
    status: Option<String>,
    metadata: Vec<(String, String)>,
    views: Vec<View>,
    view: String,
    incomplete: bool,
    /// The parts in reading order, each followed by its own.
    parts: Vec<Part>,
    part_connections: Vec<PartConnection>,
    /// Connections of the entry itself, and of parts that only another view has.
    connections: Vec<EntryConnection>,
    entries: BTreeMap<String, Entry>,
    #[schema(required = true)]
    compose: Option<ComposeQuery>,
}

#[derive(Debug, Eq, PartialEq, Serialize, utoipa::ToSchema)]
struct View {
    key: String,
    label: String,
    #[schema(value_type = BTreeMap<String, String>)]
    at: Coordinates,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Part {
    #[schema(required = true)]
    parent: Option<usize>,
    /// What selects this part in a mapping.
    #[schema(required = true)]
    target: Option<String>,
    dimension: String,
    unit: String,
    value: String,
    label: String,
    /// Whether mappings are expected to cover this position.
    regular: bool,
    #[schema(required = true)]
    title: Option<String>,
    #[schema(required = true)]
    date: Option<String>,
}

#[utoipa::path(
    get, path = "/api/entry",
    operation_id = "getEntry",
    summary = "Show an entry, its parts and what they are mapped to",
    params(EntryQuery),
    responses(
        (status = 200, description = "Show an entry, its parts and what they are mapped to", body = EntryDetails),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn entry(
    State(app): State<WebState>,
    Query(query): Query<EntryQuery>,
) -> WebResult<Json<EntryDetails>> {
    let reference = &query.reference;
    let found = app.catalog.inspect(reference).await?;
    let connections = match app.visible_revision().await? {
        Some(revision) => app
            .index
            .connections(slice::from_ref(reference), Some(&revision))
            .await
            .map_err(index_error)?
            .remove(reference)
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let references = connections
        .iter()
        .map(|connection| connection.reference.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let entries = app.catalog.lookup(&references).await?;
    let document = found.document.as_ref();
    let (outline, compared) = if document.is_some_and(|document| !document.targets.is_empty()) {
        let compared = references
            .into_iter()
            .filter(|reference| query.compare.as_deref() == Some(reference.namespace()))
            .filter(|reference| {
                let entry = entries[reference].document.as_ref();
                entry.is_some_and(|document| !document.targets.is_empty())
            })
            .collect();
        outlines(&app, reference, query.view, compared).await?
    } else {
        Default::default()
    };

    let mut placement = Placement::new(outline, &entries, &compared);
    for connection in &connections {
        placement.place(connection);
    }
    placement.outline.sort();
    let outline = &placement.outline;
    let order = reading_order(outline);
    let positions = order
        .iter()
        .enumerate()
        .map(|(position, &part)| (part, position))
        .collect::<HashMap<_, _>>();
    let targets = targets(document).collect::<Vec<_>>();
    let parts = order
        .iter()
        .map(|&part| {
            let dimensions = outline.dimensions(part);
            let target = targets.iter().find(|(_, fields)| *fields == dimensions);
            let part = &outline.parts[part];
            Part {
                parent: part.parent.map(|parent| positions[&parent]),
                target: target.map(|(name, _)| (*name).to_owned()),
                dimension: part.dimension.to_string(),
                unit: unit(document, part.dimension.as_str()),
                label: coordinate_label(reference, part.dimension.as_str(), &part.value),
                value: part.value.clone(),
                regular: part.regular,
                title: part.details.titles.first().cloned(),
                date: part.details.date.clone(),
            }
        })
        .collect();
    let views = outline.views.iter().map(|view| View::new(reference, view));
    let (views, view, incomplete) = (views.collect(), view_key(&outline.view), outline.incomplete);
    let (part_connections, connections) = placement.connections(&order, query.compare.is_some());
    Ok(Json(EntryDetails {
        entry: Entry::new(reference, document),
        state: found.state,
        status: document.and_then(|document| document.status.clone()),
        compose: document.map(|_| ComposeQuery {
            left: Some(reference.to_string()),
            ..ComposeQuery::default()
        }),
        metadata: found.metadata,
        views,
        view,
        incomplete,
        parts,
        part_connections,
        connections,
        entries: entries
            .iter()
            .map(|(reference, entry)| {
                let shown = Entry::new(reference, entry.document.as_ref());
                (reference.to_string(), shown)
            })
            .collect(),
    }))
}

async fn outlines(
    app: &App,
    reference: &NativeRef,
    view: Option<String>,
    compared: Vec<NativeRef>,
) -> WebResult<(Outline, BTreeMap<NativeRef, Outline>)> {
    let url = app.database_url.clone();
    let reference = reference.clone();
    trakkin_mappings_source::registry::blocking(move || {
        with_observations(&url, |reader| {
            let mut outline = Outline::read(reader, &reference, None)?;
            let chosen = outline
                .views
                .iter()
                .find(|known| Some(view_key(known)) == view && **known != outline.view);
            if let Some(chosen) = chosen.cloned() {
                outline = Outline::read(reader, &reference, Some(&chosen))?;
            }
            let compared = compared
                .into_iter()
                .filter_map(|reference| {
                    let outline = Outline::read(reader, &reference, None).ok()?;
                    Some((reference, outline))
                })
                .collect();
            Ok((outline, compared))
        })
    })
    .await?
    .map_err(|error| {
        eprintln!("Parts unavailable: {error:#}");
        WebError::unavailable("This entry is being refreshed. Try again in a moment.")
    })
}

impl View {
    fn new(reference: &NativeRef, view: &Coordinates) -> Self {
        Self {
            key: view_key(view),
            at: view.clone(),
            label: view
                .iter()
                .map(|(name, value)| coordinate_label(reference, name.as_str(), value))
                .collect::<Vec<_>>()
                .join(" \u{00b7} "),
        }
    }
}

fn reading_order(outline: &Outline) -> Vec<usize> {
    let mut order = Vec::with_capacity(outline.parts.len());
    let mut next = outline.roots();
    next.reverse();
    while let Some(part) = next.pop() {
        order.push(part);
        next.extend(outline.parts[part].parts.iter().rev());
    }
    order
}

pub(crate) fn view_key(view: &Coordinates) -> String {
    view.values().cloned().collect::<Vec<_>>().join(",")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use trakkin_mappings_source::testing::publish_source;

    use super::*;
    use crate::testing::corpus::serve;

    const MAPPINGS: &[&str] = &[
        "example.left://item/1 :: episode(episode=1..3)
        <=> example.right://item/3 :: episode(episode=1..3, order=official, season=1)\n",
        "example.left://item/2
        <=> example.right://item/3 :: episode(episode=1, order=official, season=0)\n",
    ];

    fn publish(url: &str) {
        publish_source(
            url,
            "example.left",
            &["item"],
            &[
                (
                    "item:1",
                    json!({"id": 1, "kind": "show", "title": "Sky", "episodes": 4}),
                    json!({}),
                ),
                (
                    "item:2",
                    json!({"id": 2, "kind": "film", "title": "Sky: The Film"}),
                    json!({}),
                ),
            ],
        );
        publish_source(
            url,
            "example.right",
            &["item", "part"],
            &[
                (
                    "item:3",
                    json!({"id": 3, "kind": "series", "title": "Sky", "parts": [4]}),
                    json!({}),
                ),
                (
                    "part:4",
                    json!({"id": 4, "kind": "part", "number": 1, "episodes": [
                        {"id": 5, "number": 1, "title": "Dawn", "date": "2025-01-01"},
                        {"id": 6, "number": 2, "title": "Dusk", "date": "2025-01-08"}
                    ]}),
                    json!({"parent": "item:3"}),
                ),
            ],
        );
    }

    async fn open(app: &WebState, reference: &str, compare: Option<&str>) -> Value {
        let query = EntryQuery {
            reference: reference.parse().unwrap(),
            view: None,
            compare: compare.map(str::to_owned),
        };
        let Json(details) = entry(State(app.clone()), Query(query)).await.unwrap();
        serde_json::to_value(details).unwrap()
    }

    #[test]
    fn an_entry_places_its_mappings_on_its_parts() {
        serve(publish, Some(MAPPINGS), async |app| {
            let show = open(&app, "example.left://item/1", None).await;
            assert_eq!(show["parts"].as_array().unwrap().len(), 4);
            assert_eq!(show["connections"], json!([]));
            let connection = &show["part_connections"][0];
            assert_eq!(show["part_connections"].as_array().unwrap().len(), 1);
            assert_eq!(connection["first"], 0);
            assert_eq!(connection["count"], 3);
            assert_eq!(
                connection["places"],
                json!([{"within": "Season 1", "unit": "", "first": "1", "last": "3"}])
            );

            let film = open(&app, "example.left://item/2", None).await;
            assert_eq!(film["parts"], json!([]));
            assert_eq!(film["connections"][0]["to"], "example.right://item/3");
            assert_eq!(film["connections"][0]["there"][0]["within"], "Specials");
        });
    }

    #[test]
    fn an_entry_shows_mapped_parts_its_source_lacks() {
        serve(publish, Some(MAPPINGS), async |app| {
            let series = open(&app, "example.right://item/3", None).await;
            let parts = series["parts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|part| {
                    let text = |field: &str| part[field].as_str();
                    (text("label").unwrap(), text("title"), text("target"))
                })
                .collect::<Vec<_>>();
            assert_eq!(
                parts,
                [
                    ("Season 1", None, None),
                    ("Episode 1", Some("Dawn"), Some("episode")),
                    ("Episode 2", Some("Dusk"), Some("episode")),
                    ("Episode 3", None, Some("episode")),
                    ("Specials", None, None),
                    ("Episode 1", None, Some("episode")),
                ]
            );
            let connections = series["part_connections"].as_array().unwrap();
            assert_eq!(
                connections
                    .iter()
                    .map(|connection| (
                        &connection["first"],
                        &connection["count"],
                        &connection["to"]
                    ))
                    .collect::<Vec<_>>(),
                [
                    (&json!(1), &json!(3), &json!("example.left://item/1")),
                    (&json!(5), &json!(1), &json!("example.left://item/2")),
                ]
            );
        });
    }

    #[test]
    fn comparing_adds_the_titles_and_dates_of_the_other_source() {
        serve(publish, Some(MAPPINGS), async |app| {
            let show = open(&app, "example.left://item/1", Some("example.right")).await;
            let compared = show["part_connections"]
                .as_array()
                .unwrap()
                .iter()
                .map(|connection| (connection["title"].as_str(), connection["date"].as_str()))
                .collect::<Vec<_>>();
            assert_eq!(
                compared,
                [
                    (Some("Dawn"), Some("2025-01-01")),
                    (Some("Dusk"), Some("2025-01-08")),
                    (None, None),
                ]
            );
        });
    }
}
