use std::collections::{BTreeMap, BTreeSet, HashMap};

use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_index::{Connection, Span};
use trakkin_mappings_language::{Coordinates, Digest, Fragment, NativeRef};
use trakkin_mappings_source::{
    projection::{Outline, UnitDetails, coordinate_label},
    storage::with_observations,
};

use crate::{
    author::ComposeQuery,
    places::{Entries, Place, Stretch, Values, targets, unit},
    presentation::Entry,
    response::{WebError, WebResult, index_error},
    state::{App, WebState},
};

const MOST_ADDED_PARTS: usize = 2000;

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
    #[schema(required = true)]
    title: Option<String>,
    #[schema(required = true)]
    date: Option<String>,
}

/// Connects `count` parts, one by one, to consecutive positions. A single part can lead to several
/// places, and without any it leads to the entry itself.
#[derive(Serialize, utoipa::ToSchema)]
struct PartConnection {
    first: usize,
    count: usize,
    #[schema(value_type = String)]
    to: NativeRef,
    #[schema(value_type = Option<String>, required = true)]
    via: Option<NativeRef>,
    #[schema(value_type = Vec<String>)]
    mappings: Vec<Digest>,
    places: Vec<Place>,
    #[schema(required = true)]
    title: Option<String>,
    #[schema(required = true)]
    date: Option<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct EntryConnection {
    #[schema(value_type = String)]
    to: NativeRef,
    #[schema(value_type = Option<String>, required = true)]
    via: Option<NativeRef>,
    #[schema(value_type = Vec<String>)]
    mappings: Vec<Digest>,
    here: Vec<Place>,
    there: Vec<Place>,
}

struct Candidate<'a> {
    to: &'a NativeRef,
    via: Option<&'a NativeRef>,
    mappings: Vec<&'a Digest>,
    rank: usize,
    here: Vec<Place>,
    there: Vec<Place>,
    details: Option<UnitDetails>,
}

struct Placement<'a> {
    outline: Outline,
    entries: &'a Entries,
    compared: &'a BTreeMap<NativeRef, Outline>,
    parts: BTreeMap<usize, Vec<Candidate<'a>>>,
    itself: Vec<Candidate<'a>>,
    elsewhere: Vec<Candidate<'a>>,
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
            .connections(reference, Some(&revision))
            .await
            .map_err(index_error)?,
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
                title: part.details.titles.first().cloned(),
                date: part.details.date.clone(),
            }
        })
        .collect();
    let views = outline.views.iter().map(|view| View::new(reference, view));
    let (views, view, incomplete) = (views.collect(), key(&outline.view), outline.incomplete);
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
                .find(|known| Some(key(known)) == view && **known != outline.view);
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
            key: key(view),
            at: view.clone(),
            label: view
                .iter()
                .map(|(name, value)| coordinate_label(reference, name.as_str(), value))
                .collect::<Vec<_>>()
                .join(" \u{00b7} "),
        }
    }
}

impl<'a> Placement<'a> {
    fn new(
        outline: Outline,
        entries: &'a Entries,
        compared: &'a BTreeMap<NativeRef, Outline>,
    ) -> Self {
        Self {
            outline,
            entries,
            compared,
            parts: BTreeMap::new(),
            itself: Vec::new(),
            elsewhere: Vec::new(),
        }
    }

    fn place(&mut self, connection: &'a Connection) {
        match &connection.span {
            Span::Positional(fragment) => self.place_fragment(connection, fragment),
            Span::Collective { here, there } => {
                let there = there
                    .iter()
                    .filter_map(|interval| Place::new(interval, self.entries))
                    .collect::<Vec<_>>();
                for interval in here {
                    let candidate = || Candidate::new(connection, 0, there.clone());
                    match Stretch::new(interval) {
                        Some(stretch) => {
                            self.place_stretch(&stretch, connection.via.is_none(), |_| candidate());
                        }
                        None => self.itself.push(candidate()),
                    }
                }
            }
        }
    }

    fn place_fragment(&mut self, connection: &'a Connection, fragment: &Fragment) {
        let (entries, compared) = (self.entries, self.compared);
        let there = Stretch::new(&fragment.target);
        let rank = there.as_ref().map_or(0, |there| there.rank);
        let candidate = |values: Option<Values>| {
            let place = there
                .as_ref()
                .zip(values)
                .map(|(there, values)| there.place(&values, entries));
            Candidate::new(connection, rank, place.into_iter().collect())
        };
        let Some(here) = Stretch::new(&fragment.origin) else {
            let values = there.as_ref().map(|there| there.values.clone());
            return self.itself.push(candidate(values));
        };
        self.place_stretch(&here, connection.via.is_none(), |values| {
            let reached = there
                .as_ref()
                .and_then(|there| there.reached(values, fragment));
            let details = there
                .as_ref()
                .zip(reached.as_ref())
                .and_then(|(there, at)| {
                    let outline = compared.get(there.reference)?;
                    let part = outline.find(&there.path(&at.first()))?;
                    Some(outline.parts[part].details.clone())
                });
            Candidate {
                details,
                ..candidate(reached)
            }
        });
    }

    fn place_stretch(
        &mut self,
        here: &Stretch<'_>,
        direct: bool,
        candidate: impl Fn(&Values) -> Candidate<'a>,
    ) {
        if !here.view.is_empty() && here.view != self.outline.view {
            if direct {
                self.elsewhere.push(Candidate {
                    here: vec![here.place(&here.values, self.entries)],
                    ..candidate(&here.values)
                });
            }
            return;
        }
        for values in here.each(&here.values, &self.outline) {
            let path = here.path(&values.first());
            let part = match self.outline.find(&path) {
                Some(part) => part,
                None if direct && self.outline.parts.len() < MOST_ADDED_PARTS => {
                    self.outline.insert(&path)
                }
                None => continue,
            };
            self.parts.entry(part).or_default().push(candidate(&values));
        }
    }

    fn connections(
        self,
        order: &[usize],
        comparing: bool,
    ) -> (Vec<PartConnection>, Vec<EntryConnection>) {
        let outline = &self.outline;
        let chosen = self
            .parts
            .into_iter()
            .map(|(part, candidates)| (part, choose(candidates)))
            .collect::<BTreeMap<_, _>>();
        let mut inside = BTreeMap::<usize, BTreeSet<&NativeRef>>::new();
        for (&part, candidates) in &chosen {
            let mut above = outline.parts[part].parent;
            while let Some(parent) = above {
                let found = inside.entry(parent).or_default();
                found.extend(candidates.iter().map(|candidate| candidate.to));
                above = outline.parts[parent].parent;
            }
        }
        let linked = chosen
            .values()
            .flatten()
            .map(|candidate| (candidate.to, candidate.via.is_none()))
            .collect::<BTreeSet<_>>();

        let mut part_connections = Vec::<PartConnection>::new();
        let mut latest = HashMap::new();
        for (position, part) in order.iter().enumerate() {
            for candidate in chosen.get(part).into_iter().flatten() {
                if inside
                    .get(part)
                    .is_some_and(|found| found.contains(candidate.to))
                {
                    continue;
                }
                let run = latest
                    .get(candidate.to)
                    .map(|&run: &usize| &mut part_connections[run])
                    .filter(|run| !comparing && candidate.continues(run, position));
                if let Some(run) = run {
                    run.count += 1;
                    run.places[0].last.clone_from(&candidate.there[0].last);
                } else {
                    latest.insert(candidate.to, part_connections.len());
                    part_connections.push(PartConnection::new(position, candidate));
                }
            }
        }

        let sources = linked
            .iter()
            .filter(|(_, direct)| *direct)
            .map(|(to, _)| to.namespace())
            .collect::<BTreeSet<_>>();
        let mut connections = choose(self.itself);
        connections.retain(|candidate| {
            candidate.via.is_none() || !sources.contains(candidate.to.namespace())
        });
        let mut elsewhere = choose(self.elsewhere);
        elsewhere.retain(|candidate| {
            !linked.iter().any(|(to, _)| *to == candidate.to)
                && !connections.iter().any(|known| known.to == candidate.to)
        });
        connections.extend(elsewhere);
        let connections = connections.into_iter().map(EntryConnection::from);
        (part_connections, connections.collect())
    }
}

impl<'a> Candidate<'a> {
    fn new(connection: &'a Connection, rank: usize, there: Vec<Place>) -> Self {
        Self {
            to: &connection.reference,
            via: connection.via.as_ref(),
            mappings: connection.mappings.iter().collect(),
            rank,
            here: Vec::new(),
            there,
            details: None,
        }
    }

    fn continues(&self, run: &PartConnection, position: usize) -> bool {
        run.first + run.count == position
            && run.via.as_ref() == self.via
            && run.mappings.iter().eq(self.mappings.iter().copied())
            && matches!(
                (run.places.as_slice(), self.there.as_slice()),
                ([known], [next])
                    if next.follows(known) && known.count() == Some(run.count) && next.count() == Some(1)
            )
    }
}

impl PartConnection {
    fn new(first: usize, candidate: &Candidate<'_>) -> Self {
        let details = candidate.details.as_ref();
        Self {
            first,
            count: 1,
            to: candidate.to.clone(),
            via: candidate.via.cloned(),
            mappings: candidate.mappings.iter().copied().cloned().collect(),
            places: candidate.there.clone(),
            title: details.and_then(|details| details.titles.first().cloned()),
            date: details.and_then(|details| details.date.clone()),
        }
    }
}

impl From<Candidate<'_>> for EntryConnection {
    fn from(candidate: Candidate<'_>) -> Self {
        Self {
            to: candidate.to.clone(),
            via: candidate.via.cloned(),
            mappings: candidate.mappings.into_iter().cloned().collect(),
            here: candidate.here,
            there: candidate.there,
        }
    }
}

/// Keeps one candidate for each entry: direct ones before others at the same source, and the
/// counterpart's preferred view before its others.
fn choose(mut candidates: Vec<Candidate<'_>>) -> Vec<Candidate<'_>> {
    let direct = candidates
        .iter()
        .filter(|candidate| candidate.via.is_none())
        .map(|candidate| candidate.to.namespace())
        .collect::<BTreeSet<_>>();
    candidates
        .retain(|candidate| candidate.via.is_none() || !direct.contains(candidate.to.namespace()));
    candidates.sort_by_key(|candidate| candidate.rank);
    let mut chosen = Vec::<Candidate<'_>>::new();
    for candidate in candidates {
        match chosen.iter_mut().find(|known| known.to == candidate.to) {
            Some(known) if known.rank == candidate.rank && known.via == candidate.via => {
                extend(&mut known.here, candidate.here);
                extend(&mut known.there, candidate.there);
                extend(&mut known.mappings, candidate.mappings);
            }
            Some(_) => {}
            None => chosen.push(candidate),
        }
    }
    chosen
}

fn extend<T: PartialEq>(known: &mut Vec<T>, others: Vec<T>) {
    for other in others {
        if !known.contains(&other) {
            known.push(other);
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

fn key(view: &Coordinates) -> String {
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
