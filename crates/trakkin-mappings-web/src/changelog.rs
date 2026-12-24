use std::collections::{BTreeMap, BTreeSet};

use axum::{
    Json,
    extract::{Path, Query, State},
};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use trakkin_mappings_changelog::{Change, Day, History, Mapping, Selection};
use trakkin_mappings_language::{NativeRef, Record, Value};
use trakkin_mappings_source::{registry::registered, storage::catalog::NativeEntry};

use crate::{
    presentation::{Entry, Pair, relationship, value},
    response::{WebError, WebResult},
    search::page_size,
    state::{App, WebState},
};

const DAYS_PER_PAGE: usize = 30;
const LONGEST_RANGE: u64 = 100_000;

type Positions = BTreeMap<Vec<Field>, BTreeSet<u64>>;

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
    sources: BTreeMap<&'static str, SourceLabel>,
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
struct SourceLabel {
    name: &'static str,
    #[schema(required = true)]
    icon_url: Option<&'static str>,
}

#[derive(Serialize, utoipa::ToSchema)]
pub(crate) struct ChangedMapping {
    key: String,
    entry: Entry,
    detail: String,
    pair: Pair,
    relation: &'static str,
    coverage: Vec<Coverage>,
    added: Vec<String>,
    removed: Vec<String>,
}

#[derive(Debug, Eq, PartialEq, Serialize, utoipa::ToSchema)]
struct Coverage {
    label: String,
    linked: usize,
    added: usize,
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
struct Field {
    name: String,
    number: Option<u64>,
    text: String,
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Target {
    depth: usize,
    name: String,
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
    let sources = registered()
        .iter()
        .map(|source| {
            let label = SourceLabel {
                name: source
                    .attribution
                    .map_or(source.namespace, |attribution| attribution.name),
                icon_url: source.icon_url,
            };
            (source.namespace, label)
        })
        .collect();
    Ok(Json(Changelog {
        days: page.days,
        sources,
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
        .map(|selection| selection.root.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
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
    fn new(mapping: &Mapping, entries: &BTreeMap<NativeRef, NativeEntry>) -> Option<Self> {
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
        let pair = Pair::entries(statement, entries);
        let entry = pair.primary().clone();
        let relation = relationship(pair.operator);
        let (detail, coverage) = coverage(mapping, &entry.reference).unwrap_or_else(|| {
            let detail = match pair.operator {
                "<=>" => entry.metadata(),
                _ => relation.to_owned(),
            };
            (detail, Vec::new())
        });
        let statements = |records: &mut dyn Iterator<Item = &Record>| {
            records.map(Record::authored_statement).collect::<Vec<_>>()
        };
        Some(Self {
            key: statement
                .selections()
                .map(|selection| selection.root.as_str())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join(" "),
            detail,
            relation,
            entry,
            pair,
            coverage,
            added: statements(&mut mapping.added()),
            removed: statements(&mut mapping.removed()),
        })
    }
}

impl Field {
    fn new(name: &str, content: &Value) -> Self {
        let text = value(content);
        Self {
            name: name.to_owned(),
            number: text.parse().ok(),
            text,
        }
    }
}

fn coverage(mapping: &Mapping, root: &NativeRef) -> Option<(String, Vec<Coverage>)> {
    let before = positions(mapping.before(), root);
    let mut added = positions(mapping.added(), root);
    for (target, groups) in &mut added {
        for (group, numbers) in &mut *groups {
            if let Some(known) = before.get(target).and_then(|groups| groups.get(group)) {
                numbers.retain(|number| !known.contains(number));
            }
        }
        groups.retain(|_, numbers| !numbers.is_empty());
    }
    let count = |groups: &Positions| groups.values().map(BTreeSet::len).sum::<usize>();
    let (target, added) = added
        .iter()
        .filter(|(_, groups)| !groups.is_empty())
        .max_by_key(|(target, groups)| (target.depth, count(groups)))?;
    let linked = positions(mapping.after(), root).remove(target)?;
    let mut detail = match added.first_key_value() {
        Some((group, _)) if added.len() == 1 => labels(group),
        _ => Vec::new(),
    };
    let total = count(added);
    let numbers = added.values().next()?;
    let (first, last) = (numbers.first()?, numbers.last()?);
    detail.push(if added.len() > 1 || (last - first) as usize >= total {
        format!("{total} {}s", target.name)
    } else if first == last {
        format!("{} {first}", target.name)
    } else {
        format!("{} {first}\u{2013}{last}", target.name)
    });
    let coverage = linked
        .iter()
        .map(|(group, numbers)| Coverage {
            label: labels(group).join(" \u{00b7} "),
            linked: numbers.len(),
            added: added.get(group).map_or(0, BTreeSet::len),
        })
        .collect();
    Some((detail.join(" \u{00b7} "), coverage))
}

fn positions<'a>(
    records: impl Iterator<Item = &'a Record>,
    root: &NativeRef,
) -> BTreeMap<Target, Positions> {
    let mut targets = BTreeMap::<_, Positions>::new();
    for selection in records.flat_map(|record| record.statement().selections()) {
        let Some(selector) = &selection.selector else {
            continue;
        };
        let Some(predicate) = selector.predicates.get(&selector.target) else {
            continue;
        };
        if &selection.root != root {
            continue;
        }
        let group = selector
            .predicates
            .iter()
            .filter(|(name, _)| **name != selector.target)
            .map(|(name, predicate)| Field::new(name.as_str(), &predicate.value))
            .collect::<Vec<_>>();
        let target = Target {
            depth: group.len(),
            name: selector.target.to_string(),
        };
        targets
            .entry(target)
            .or_default()
            .entry(group)
            .or_default()
            .extend(numbers(&predicate.value));
    }
    targets
}

fn numbers(value: &Value) -> Vec<u64> {
    match value {
        Value::Scalar(number) => number.parse().into_iter().collect(),
        Value::Set(numbers) => numbers.iter().flat_map(|number| number.parse()).collect(),
        Value::Range { lower, upper } => match (lower.parse::<u64>(), upper) {
            (Ok(first), Some(last)) => match last.parse::<u64>() {
                Ok(last) if last < first.saturating_add(LONGEST_RANGE) => (first..=last).collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        },
    }
}

fn labels(group: &[Field]) -> Vec<String> {
    group
        .iter()
        .map(|field| format!("{} {}", field.name, field.text))
        .collect()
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
            &["item", "part"],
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

                assert_eq!(days().await["days"], json!([]));
                app.changelog.record_mappings(&history, &head).await.unwrap();
                let listed = days().await;
                assert_eq!(listed["earlier"], Value::Null);
                assert_eq!(listed["sources"]["example.left"]["name"], "example.left");
                let day = &listed["days"][0]["day"];
                let added = changed(day, Change::Added).await;
                assert_eq!(added.as_array().unwrap().len(), 1);
                assert_eq!(added[0]["entry"]["title"], "Sky");
                assert_eq!(added[0]["detail"], "season 1 \u{00b7} episode 1\u{2013}12");
                assert_eq!(added[0]["relation"], "Equivalent");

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
                assert_eq!(added[0]["detail"], "film \u{00b7} 2021");
                assert_eq!(added[0]["coverage"], json!([]));
                let updated = changed(day, Change::Updated).await;
                assert_eq!(updated[0]["detail"], "4 episodes");
                assert_eq!(
                    updated[0]["coverage"],
                    json!([
                        {"label": "season 1", "linked": 12, "added": 0},
                        {"label": "season 2", "linked": 3, "added": 3},
                        {"label": "season 10", "linked": 1, "added": 1},
                    ])
                );
                assert_eq!(updated[0]["added"].as_array().unwrap().len(), 2);
                assert_eq!(updated[0]["removed"], json!([]));
            });
    }
}
