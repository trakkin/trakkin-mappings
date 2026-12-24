use std::collections::{BTreeMap, BTreeSet};

use axum::{
    Json,
    extract::{Query, State},
};
use serde::{Deserialize, Serialize};
use trakkin_mappings_language::{
    Alignment, Coordinates, Digest, EvaluationBudget, Expression, Interval, Meaning, NativeRef,
    Record, evaluate,
};
use trakkin_mappings_source::{projection::Outline, storage::with_observations};

use crate::{
    author::ComposeQuery,
    places::{Entries, Place, Stretch, Values},
    presentation::{Entry, relationship},
    record::parse_record,
    response::{WebError, WebResult},
    state::{App, WebState},
};

const MOST_MAPPINGS: usize = 100;

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct MappingsQuery {
    /// Up to 100 mapping digests, separated by commas.
    ids: String,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Mapping {
    #[schema(value_type = String)]
    id: Digest,
    comparison: Comparison,
    edit: ComposeQuery,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Comparison {
    pub operator: &'static str,
    pub relation: &'static str,
    left: Vec<ComparedEntry>,
    right: Vec<ComparedEntry>,
    positions: Vec<Aligned>,
    record: String,
}

#[derive(Serialize, utoipa::ToSchema)]
struct ComparedEntry {
    entry: Entry,
    places: Vec<Place>,
}

#[derive(Default, Serialize, utoipa::ToSchema)]
struct Aligned {
    #[schema(required = true)]
    left: Option<Position>,
    #[schema(required = true)]
    right: Option<Position>,
}

#[derive(Clone, Serialize, utoipa::ToSchema)]
struct Position {
    place: Place,
    #[schema(required = true)]
    title: Option<String>,
    #[schema(required = true)]
    date: Option<String>,
}

#[derive(Default)]
struct Outlines(BTreeMap<(NativeRef, Coordinates), Outline>);

#[utoipa::path(
    get, path = "/api/mappings",
    operation_id = "getMappings",
    summary = "Compare the two sides of reviewed mappings",
    params(MappingsQuery),
    responses(
        (status = 200, description = "Compare the two sides of reviewed mappings", body = Vec<Mapping>),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn mappings(
    State(app): State<WebState>,
    Query(query): Query<MappingsQuery>,
) -> WebResult<Json<Vec<Mapping>>> {
    let ids = query
        .ids
        .split(',')
        .take(MOST_MAPPINGS)
        .map(str::parse)
        .collect::<Result<Vec<Digest>, _>>()
        .map_err(WebError::bad)?;
    let mut records = app.index.record_sources(&ids).await?;
    let (ids, records): (Vec<_>, Vec<_>) = ids
        .into_iter()
        .filter_map(|id| records.remove_entry(&id))
        .unzip();
    let comparisons = compare(&app, &records).await?;
    Ok(Json(
        ids.into_iter()
            .zip(comparisons)
            .map(|(id, comparison)| Mapping {
                edit: ComposeQuery {
                    edit: Some(id.clone()),
                    ..ComposeQuery::default()
                },
                id,
                comparison,
            })
            .collect(),
    ))
}

pub(crate) async fn compare(app: &App, records: &[String]) -> WebResult<Vec<Comparison>> {
    let parsed = records
        .iter()
        .map(|text| parse_record(text))
        .collect::<WebResult<Vec<_>>>()?;
    let references = parsed
        .iter()
        .flat_map(|record| record.statement().selections())
        .map(|selection| selection.root.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let entries = app.catalog.lookup(&references).await?;
    let meanings = parsed
        .iter()
        .map(|record| evaluate(record, &mut EvaluationBudget::default()).ok())
        .collect::<Vec<_>>();
    let outlines = Outlines::read(app, &meanings, &entries).await?;
    Ok(parsed
        .iter()
        .zip(&meanings)
        .map(|(record, meaning)| Comparison::new(record, meaning.as_ref(), &entries, &outlines))
        .collect())
}

impl Comparison {
    fn new(
        record: &Record,
        meaning: Option<&Meaning>,
        entries: &Entries,
        outlines: &Outlines,
    ) -> Self {
        let statement = record.statement();
        let operator = statement.operator.as_str();
        let side = |expression: &Expression, intervals: Option<&Vec<Interval>>| {
            let mut sides = Vec::<ComparedEntry>::new();
            for selection in &expression.selections {
                if sides
                    .iter()
                    .any(|side| side.entry.reference == selection.root)
                {
                    continue;
                }
                sides.push(ComparedEntry {
                    entry: Entry::resolve(&selection.root, entries),
                    places: intervals
                        .into_iter()
                        .flatten()
                        .filter(|interval| interval.domain.root() == &selection.root)
                        .filter_map(|interval| Place::new(interval, entries))
                        .collect(),
                });
            }
            sides
        };
        Self {
            operator,
            relation: relationship(operator),
            left: side(&statement.left, meaning.map(|meaning| &meaning.left)),
            right: side(&statement.right, meaning.map(|meaning| &meaning.right)),
            positions: meaning.map_or_else(Vec::new, |meaning| outlines.align(meaning, entries)),
            record: record.authored_statement(),
        }
    }
}

impl Outlines {
    async fn read(app: &App, meanings: &[Option<Meaning>], entries: &Entries) -> WebResult<Self> {
        let needed = meanings
            .iter()
            .flatten()
            .flat_map(|meaning| meaning.left.iter().chain(&meaning.right))
            .filter_map(Stretch::new)
            .filter(|stretch| {
                entries
                    .get(stretch.reference)
                    .is_some_and(|entry| entry.document.is_some())
            })
            .map(|stretch| (stretch.reference.clone(), stretch.view))
            .collect::<BTreeSet<_>>();
        if needed.is_empty() {
            return Ok(Self::default());
        }
        let url = app.database_url.clone();
        let outlines = trakkin_mappings_source::registry::blocking(move || {
            with_observations(&url, |reader| {
                Ok(needed
                    .into_iter()
                    .filter_map(|(reference, view)| {
                        let outline = Outline::read(reader, &reference, Some(&view)).ok()?;
                        Some(((reference, view), outline))
                    })
                    .collect())
            })
        })
        .await??;
        Ok(Self(outlines))
    }

    fn align(&self, meaning: &Meaning, entries: &Entries) -> Vec<Aligned> {
        let unknown = Outline::default();
        let outline = |stretch: &Stretch<'_>| {
            let key = (stretch.reference.clone(), stretch.view.clone());
            self.0.get(&key).unwrap_or(&unknown)
        };
        let positions = |stretch: &Stretch<'_>, values: &Values| {
            let outline = outline(stretch);
            let positions = stretch.each(values, outline).into_iter();
            positions
                .map(|values| Position::new(stretch, &values, outline, entries))
                .collect::<Vec<_>>()
        };
        let Alignment::Positional(fragments) = &meaning.alignment else {
            let side = |intervals: &[Interval]| {
                intervals
                    .iter()
                    .filter_map(Stretch::new)
                    .flat_map(|stretch| positions(&stretch, &stretch.values))
                    .collect()
            };
            return aligned(side(&meaning.left), side(&meaning.right));
        };
        let mut rows = Vec::new();
        for fragment in fragments {
            let (Some(left), Some(right)) = (
                Stretch::new(&fragment.origin),
                Stretch::new(&fragment.target),
            ) else {
                continue;
            };
            let mut previous = None;
            for values in left.each(&left.values, outline(&left)) {
                let reached = right.reached(&values, fragment);
                let there = if reached == previous {
                    Vec::new()
                } else {
                    reached
                        .iter()
                        .flat_map(|values| positions(&right, values))
                        .collect()
                };
                previous = reached;
                rows.extend(aligned(positions(&left, &values), there));
            }
        }
        rows
    }
}

impl Position {
    fn new(stretch: &Stretch<'_>, values: &Values, outline: &Outline, entries: &Entries) -> Self {
        let part = outline.find(&stretch.path(&values.first()));
        let details = part.map(|part| &outline.parts[part].details);
        Self {
            place: stretch.place(values, entries),
            title: details.and_then(|details| details.titles.first().cloned()),
            date: details.and_then(|details| details.date.clone()),
        }
    }
}

fn aligned(left: Vec<Position>, right: Vec<Position>) -> Vec<Aligned> {
    let rows = left.len().max(right.len());
    let (mut left, mut right) = (left.into_iter(), right.into_iter());
    (0..rows)
        .map(|_| Aligned {
            left: left.next(),
            right: right.next(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use trakkin_mappings_language::parse;
    use trakkin_mappings_source::testing::publish_source;

    use super::*;
    use crate::testing::corpus::serve;

    #[test]
    fn a_mapping_compares_its_aligned_positions() {
        let episodes = |from: u64| {
            (from..from + 2)
                .map(|number| json!({"number": number, "title": format!("Part {number}")}))
                .collect::<Vec<_>>()
        };
        let publish = |url: &str| {
            publish_source(
                url,
                "example.left",
                &["item"],
                &[(
                    "item:1",
                    json!({"id": 1, "kind": "show", "title": "Sky", "episodes": 2}),
                    json!({}),
                )],
            );
            publish_source(
                url,
                "example.right",
                &["item", "part"],
                &[
                    (
                        "item:2",
                        json!({"id": 2, "kind": "programme", "title": "Sky", "parts": [3]}),
                        json!({}),
                    ),
                    (
                        "part:3",
                        json!({"id": 3, "kind": "part", "number": 1, "episodes": episodes(5)}),
                        json!({"parent": "item:2"}),
                    ),
                ],
            );
        };
        let text = "example.left://item/1 :: episode(episode=1..2)
        <=> example.right://item/2 :: episode(episode=5..6, season=1)\n";
        let id = parse(text).unwrap().records()[0].assertion_id();
        serve(publish, Some(&[text]), async |app| {
            let query = MappingsQuery {
                ids: id.to_string(),
            };
            let Json(found) = mappings(State(app), Query(query)).await.unwrap();
            assert_eq!(found[0].id, id);
            let comparison = &found[0].comparison;
            assert_eq!(comparison.right[0].entry.title, "Sky");
            let shown = |position: &Option<Position>| {
                let position = position.as_ref().unwrap();
                (position.place.first.clone(), position.title.clone())
            };
            let aligned = comparison
                .positions
                .iter()
                .map(|row| (shown(&row.left), shown(&row.right)))
                .collect::<Vec<_>>();
            assert_eq!(
                aligned,
                [
                    (("1".into(), None), ("5".into(), Some("Part 5".into()))),
                    (("2".into(), None), ("6".into(), Some("Part 6".into()))),
                ]
            );
        });
    }
}
