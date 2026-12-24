use std::collections::BTreeSet;

use axum::{
    Json,
    extract::{Path, Query, State},
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use trakkin_mappings_changelog::{Change, Day, History, Mapping, Selection};
use trakkin_mappings_language::{EvaluationBudget, Meaning, NativeRef, Record, evaluate};

use crate::{
    places::{Entries, Place, Stretch},
    presentation::{Entry, Pair},
    response::{WebError, WebResult},
    search::page_size,
    state::{App, WebState},
};

const DAYS_PER_PAGE: usize = 30;
const LONGEST_RANGE: usize = 100_000;

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct DaysQuery {
    #[param(value_type = Option<String>, format = Date)]
    date: Option<NaiveDate>,
}

#[derive(Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct MappingsQuery {
    change: Change,
    sources: Option<String>,
    #[serde(default)]
    #[param(required = false)]
    offset: usize,
    limit: Option<u32>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct Changelog {
    days: Vec<Day>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    later: Option<NaiveDate>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    earlier: Option<NaiveDate>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    first: Option<NaiveDate>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    last: Option<NaiveDate>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct ChangedMapping {
    key: String,
    pair: Pair,
    /// The side of the pair that is easier to recognize.
    entry: Entry,
    /// The positions of the entry that weren't connected before.
    places: Vec<Place>,
    coverage: Vec<Coverage>,
    added: Vec<String>,
    removed: Vec<String>,
}

#[derive(Serialize, utoipa::ToSchema)]
struct Coverage {
    label: String,
    linked: usize,
    added: usize,
}

struct Linked<'a> {
    stretch: Stretch<'a>,
    numbers: BTreeSet<i64>,
}

#[utoipa::path(
    get, path = "/api/changelog",
    operation_id = "getChangelog",
    summary = "List the days on which mappings or source entries changed",
    params(DaysQuery),
    responses(
        (status = 200, description = "List the days on which mappings or source entries changed", body = Changelog),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn changelog(
    State(app): State<WebState>,
    Query(query): Query<DaysQuery>,
) -> WebResult<Json<Changelog>> {
    let page = app.changelog.page(query.date, DAYS_PER_PAGE).await?;
    Ok(Json(Changelog {
        days: page.days,
        later: page.later,
        earlier: page.earlier,
        first: page.first,
        last: page.last,
    }))
}

#[utoipa::path(
    get, path = "/api/changelog/{day}",
    operation_id = "listChangedMappings",
    summary = "List the mappings that changed on one day",
    params(
        ("day" = String, Path, format = Date, description = "UTC date"),
        MappingsQuery
    ),
    responses(
        (status = 200, description = "List the mappings that changed on one day", body = Vec<ChangedMapping>),
        (status = "default", description = "Request failed", body = crate::response::Problem)
    )
)]
pub(crate) async fn mappings(
    State(app): State<WebState>,
    Path(day): Path<NaiveDate>,
    Query(query): Query<MappingsQuery>,
) -> WebResult<Json<Vec<ChangedMapping>>> {
    let Some(history) = history(&app).await? else {
        return Ok(Json(Vec::new()));
    };
    let mappings = app
        .changelog
        .mappings(
            &history,
            Selection {
                day,
                change: query.change,
                sources: query.sources.as_deref(),
                offset: query.offset,
                limit: page_size(query.limit) as usize,
            },
        )
        .await
        .map_err(|error| {
            eprintln!("Changelog unavailable: {error:#}");
            WebError::unavailable("Trakkin couldn't read the mapping history.")
        })?;
    let references = mappings
        .iter()
        .flat_map(|mapping| mapping.before().chain(mapping.after()))
        .flat_map(|record| record.statement().selections())
        .map(|selection| &selection.root)
        .collect::<Vec<_>>();
    let entries = app.catalog.lookup(&references).await?;
    Ok(Json(
        mappings
            .iter()
            .filter_map(|mapping| ChangedMapping::new(mapping, &entries))
            .collect(),
    ))
}

async fn history(app: &App) -> WebResult<Option<History>> {
    if let Some(history) = &app.history {
        return Ok(Some(history.clone()));
    }
    let Some(indexed) = app.indexed().await? else {
        return Ok(None);
    };
    Ok(Some(History::open(&indexed.location)?))
}

impl ChangedMapping {
    fn new(mapping: &Mapping, entries: &Entries) -> Option<Self> {
        let statement = mapping
            .after()
            .chain(mapping.before())
            .map(Record::statement)
            .min_by_key(|statement| {
                statement
                    .selections()
                    .filter(|selection| selection.selector.is_some())
                    .count()
            })?;
        let pair = Pair::new(statement, None, entries);
        let entry = pair
            .left
            .iter()
            .take(1)
            .chain(pair.right.iter().take(1))
            .map(|mapped| &mapped.entry)
            .max_by_key(|entry| (entry.image.is_some(), !entry.title.is_empty()))?
            .clone();
        let (places, coverage) = coverage(mapping, &entry.reference, entries);
        let statements = |records: &mut dyn Iterator<Item = &Record>| {
            records.map(Record::authored_statement).collect()
        };
        Some(Self {
            key: statement
                .selections()
                .map(|selection| selection.root.as_str())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(" "),
            pair,
            entry,
            places,
            coverage,
            added: statements(&mut mapping.added()),
            removed: statements(&mut mapping.removed()),
        })
    }
}

impl Linked<'_> {
    fn order(&self) -> Vec<(Option<i64>, &str)> {
        let within = self.stretch.within.iter();
        within
            .map(|(_, value)| (value.parse().ok(), value.as_str()))
            .collect()
    }
}

fn coverage(mapping: &Mapping, root: &NativeRef, entries: &Entries) -> (Vec<Place>, Vec<Coverage>) {
    let [before, added, after] = [
        meanings(mapping.before()),
        meanings(mapping.added()),
        meanings(mapping.after()),
    ];
    let known = linked(&before, root);
    let mut added = linked(&added, root);
    for found in &mut added {
        if let Some(known) = beside(&known, found) {
            found.numbers.retain(|number| !known.contains(number));
        }
    }
    added.retain(|found| !found.numbers.is_empty());
    let Some(depth) = added.iter().map(|found| found.stretch.within.len()).max() else {
        return Default::default();
    };
    added.retain(|found| found.stretch.within.len() == depth);
    let places = added
        .iter()
        .flat_map(|found| found.stretch.places(&found.numbers, entries))
        .collect();
    let coverage = linked(&after, root)
        .iter()
        .filter(|found| found.stretch.within.len() == depth)
        .map(|found| Coverage {
            label: found.stretch.place(&found.stretch.values, entries).within,
            linked: found.numbers.len(),
            added: beside(&added, found).map_or(0, BTreeSet::len),
        })
        .collect();
    (places, coverage)
}

fn meanings<'a>(records: impl Iterator<Item = &'a Record>) -> Vec<Meaning> {
    records
        .filter_map(|record| evaluate(record, &mut EvaluationBudget::default()).ok())
        .collect()
}

/// The numbered positions of an entry, by what they are within.
fn linked<'a>(meanings: &'a [Meaning], root: &NativeRef) -> Vec<Linked<'a>> {
    let mut linked = Vec::<Linked<'a>>::new();
    let intervals = meanings
        .iter()
        .flat_map(|meaning| meaning.left.iter().chain(&meaning.right))
        .filter(|interval| interval.domain.root() == root);
    for stretch in intervals.filter_map(Stretch::new) {
        let Some(numbers) = stretch.values.numbers() else {
            continue;
        };
        let numbers = numbers.take(LONGEST_RANGE).collect();
        let known = linked
            .iter_mut()
            .find(|known| known.stretch.beside(&stretch));
        match known {
            Some(known) => known.numbers.extend(numbers),
            None => linked.push(Linked { stretch, numbers }),
        }
    }
    linked.sort_by(|a, b| a.order().cmp(&b.order()));
    linked
}

fn beside<'a>(linked: &'a [Linked<'_>], other: &Linked<'_>) -> Option<&'a BTreeSet<i64>> {
    linked
        .iter()
        .find(|found| found.stretch.beside(&other.stretch))
        .map(|found| &found.numbers)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use serde_json::{Value, json};
    use trakkin_mappings_changelog::Changelog;
    use trakkin_mappings_corpus::{Location, testing::Repository};
    use trakkin_mappings_source::testing::{Database, fixture, publish_source};
    use trakkin_web::PublicUrl;

    use super::*;

    #[test]
    fn changed_mappings_name_their_titles_and_the_newly_linked_part() {
        fixture::install();
        let database = Database::start();
        let url = database.url.as_str();
        publish_source(
            url,
            "example.right",
            &["item"],
            &[
                (
                    "item:1",
                    json!({"id": 1, "kind": "programme", "title": "Sky", "first_date": "2020-01-01"}),
                    json!({}),
                ),
                (
                    "item:2",
                    json!({"id": 2, "kind": "film", "title": "Sea", "first_date": "2021-01-01"}),
                    json!({}),
                ),
            ],
        );
        let repository = Repository::init();
        let shard = "mappings/example.left+example.right/00/1.trk";
        repository.write(
            shard,
            "example.left://item/1 :: episode(episode=1..12) <=> example.right://item/1 :: episode(episode=1..12, season=1)\n",
        );
        let commit = |date: &str| {
            repository.run(&["add", "--all"]);
            let status = Command::new("git")
                .current_dir(repository.root())
                .env("GIT_COMMITTER_DATE", date)
                .args(["commit", "--quiet", "--message", "fixture"])
                .status()
                .unwrap();
            assert!(status.success());
            repository.git.head("refs/heads/main").unwrap()
        };
        let head = commit("2026-12-22T12:00:00Z");
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let pool = sqlx::PgPool::connect(url).await.unwrap();
                Changelog::install(&pool).await.unwrap();
                let mut app = App::new(pool, url.into(), PublicUrl::default(), None);
                let location =
                    Location::new(repository.root().to_str().unwrap(), "main").unwrap();
                let history = History::open(&location).unwrap();
                app.history = Some(history.clone());
                let app = WebState::new(app);
                let days = async || {
                    let query = Query(DaysQuery { date: None });
                    let Json(response) = super::changelog(State(app.clone()), query).await.unwrap();
                    serde_json::to_value(response).unwrap()
                };
                let changed = async |day: &Value, change| {
                    let query = Query(MappingsQuery {
                        change,
                        sources: None,
                        offset: 0,
                        limit: None,
                    });
                    let day = Path(day.as_str().unwrap().parse().unwrap());
                    let Json(response) = mappings(State(app.clone()), day, query).await.unwrap();
                    serde_json::to_value(response).unwrap()
                };

                let places = |mapping: &Value| {
                    let places = mapping["places"].as_array().unwrap().iter();
                    let text = |place: &Value, field: &str| place[field].as_str().unwrap().to_owned();
                    places
                        .map(|place| {
                            let [within, first, last] =
                                ["within", "first", "last"].map(|field| text(place, field));
                            format!("{within}: {first} to {last}")
                        })
                        .collect::<Vec<_>>()
                };

                assert_eq!(days().await["days"], json!([]));
                app.changelog.record_mappings(&history, &head).await.unwrap();
                let listed = days().await;
                assert_eq!(listed["earlier"], Value::Null);
                let day = &listed["days"][0]["day"];
                let added = changed(day, Change::Added).await;
                assert_eq!(added.as_array().unwrap().len(), 1);
                assert_eq!(added[0]["entry"]["title"], "Sky");
                assert_eq!(added[0]["pair"]["relation"], "Equivalent");
                assert_eq!(places(&added[0]), ["Season 1: 1 to 12"]);

                repository.write(
                    shard,
                    concat!(
                        "example.left://item/1 :: episode(episode=1..12) <=> example.right://item/1 :: episode(episode=1..12, season=1)\n\n",
                        "example.left://item/1 :: episode(episode=13..15) <=> example.right://item/1 :: episode(episode=1..3, season=2)\n\n",
                        "example.left://item/1 :: episode(episode=16) <=> example.right://item/1 :: episode(episode=2, season=10)\n\n",
                        "example.left://item/2 <=> example.right://item/2\n",
                    ),
                );
                let head = commit("2026-12-23T12:00:00Z");
                app.changelog.record_mappings(&history, &head).await.unwrap();
                let listed = days().await;
                assert_eq!(listed["days"].as_array().unwrap().len(), 2);
                let day = &listed["days"][0]["day"];
                let added = changed(day, Change::Added).await;
                assert_eq!(added[0]["entry"]["title"], "Sea");
                assert_eq!(added[0]["places"], json!([]));
                assert_eq!(added[0]["coverage"], json!([]));
                let updated = changed(day, Change::Updated).await;
                assert_eq!(
                    places(&updated[0]),
                    ["Season 2: 1 to 3", "Season 10: 2 to 2"]
                );
                assert_eq!(
                    updated[0]["coverage"],
                    json!([
                        {"label": "Season 1", "linked": 12, "added": 0},
                        {"label": "Season 2", "linked": 3, "added": 3},
                        {"label": "Season 10", "linked": 1, "added": 1},
                    ])
                );
                assert_eq!(updated[0]["added"].as_array().unwrap().len(), 2);
                assert_eq!(updated[0]["removed"], json!([]));
            });
    }
}
