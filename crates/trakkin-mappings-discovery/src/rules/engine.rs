use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use futures_util::TryStreamExt;
use sqlx::{PgConnection, Row, types::Json};
use trakkin_mappings_language::{Argument, Identifier, NativeRef};

use super::{Rule, RuleSet, Score, Tier, score};
use crate::{Progress, Stage, catalog::Catalog};

pub(crate) const MAX_ROWS: usize = 5_000_000;
const RULE_WORK_MEMORY: &str = "64MB";
pub(crate) const SCOPE: &str = include_str!("scope.cte");

#[derive(Clone)]
pub struct Pair {
    pub left: NativeRef,
    pub right: NativeRef,
    pub fields: Arc<[Argument]>,
    pub tier: Tier,
    pub confidence: Option<i64>,
}

pub(crate) struct RuleRun {
    pub rule: Arc<Rule>,
    pub pairs: Vec<Pair>,
    pub elapsed: Duration,
}

type Fetched = (Pair, Option<Vec<f64>>);

pub(crate) async fn run_rules(
    conn: &mut PgConnection,
    ruleset: &RuleSet,
    catalog: &Catalog,
    cached_identifiers: bool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Vec<RuleRun>> {
    prepare(conn, ruleset, catalog).await?;
    let queried = ruleset
        .rules
        .iter()
        .filter(|rule| rule.query().is_some())
        .collect::<Vec<_>>();
    let total = queried.len();
    let mut runs = Vec::with_capacity(total);
    for rule in queried {
        progress(Progress {
            stage: Stage::Matching,
            rule: Some(rule.name.clone()),
            done: runs.len(),
            total: Some(total),
        });
        runs.push(run_rule(conn, rule.clone(), catalog, cached_identifiers).await?);
    }
    set_local(conn, "statement_timeout", "0").await?;
    Ok(runs)
}

pub(crate) async fn prepare(
    conn: &mut PgConnection,
    ruleset: &RuleSet,
    catalog: &Catalog,
) -> Result<()> {
    set_local(conn, "trakkin.as_of", &ruleset.as_of.to_string()).await?;
    set_local(
        conn,
        "trakkin.date_match_tags",
        &serde_json::to_string(&ruleset.date_match_tags)?,
    )
    .await?;
    set_scope(conn, &catalog.pins, &catalog.classes).await
}

pub(crate) async fn set_scope(
    conn: &mut PgConnection,
    pins: &trakkin_mappings_source::storage::Pins,
    classes: &[String],
) -> Result<()> {
    set_local(
        conn,
        "trakkin.pins",
        &serde_json::to_string(pins.revisions())?,
    )
    .await?;
    set_local(conn, "trakkin.classes", &serde_json::to_string(classes)?).await?;
    for (name, value) in [
        ("work_mem", RULE_WORK_MEMORY),
        ("max_parallel_workers_per_gather", "0"),
        ("jit", "off"),
    ] {
        set_local(conn, name, value).await?;
    }
    Ok(())
}

pub(crate) async fn set_timeout(conn: &mut PgConnection, rule: &Rule) -> Result<()> {
    set_local(
        conn,
        "statement_timeout",
        &rule.timeout.as_millis().to_string(),
    )
    .await
}

pub(crate) async fn set_local(conn: &mut PgConnection, name: &str, value: &str) -> Result<()> {
    sqlx::query("SELECT set_config($1, $2, true) AS setting")
        .bind(name)
        .bind(value)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn run_rule(
    conn: &mut PgConnection,
    rule: Arc<Rule>,
    catalog: &Catalog,
    cached_identifiers: bool,
) -> Result<RuleRun> {
    let started = Instant::now();
    let rows = fetch(conn, &rule, catalog, cached_identifiers).await?;
    let pairs = match &rule.score {
        Some(score) => {
            let rows = rows
                .into_iter()
                .map(|(pair, features)| (pair, features.unwrap_or_default()))
                .collect();
            score::select(score::featurize(conn, score, rows).await?, score, catalog)
        }
        None => rows.into_iter().map(|(pair, _)| pair).collect(),
    };
    Ok(RuleRun {
        rule,
        pairs,
        elapsed: started.elapsed(),
    })
}

pub(crate) async fn fetch(
    conn: &mut PgConnection,
    rule: &Rule,
    catalog: &Catalog,
    cached_identifiers: bool,
) -> Result<Vec<Fetched>> {
    set_timeout(conn, rule).await?;
    let (tier, features) = if rule.score.is_some() {
        ("NULL::text", "features::jsonb")
    } else {
        ("tier::text", "NULL::jsonb")
    };
    let distinct = if rule.score.is_some() {
        ""
    } else {
        "DISTINCT ON (a, b)"
    };
    let sql = if cached_identifiers && crate::identifiers::builtin(rule) {
        crate::identifiers::CACHED
    } else {
        rule.query().expect("only queried rules are fetched")
    };
    let query = format!(
        "WITH {SCOPE}, rule AS ({sql})
         SELECT {distinct} a, b, fields, tier, features
         FROM (
             SELECT
                 least(left_ref, right_ref) AS a,
                 greatest(left_ref, right_ref) AS b,
                 coalesce(fields, '{{}}')::text[] AS fields,
                 {tier} AS tier,
                 {features} AS features
             FROM rule
             WHERE left_ref <> right_ref
         ) AS oriented
         ORDER BY a, b, tier IS DISTINCT FROM 'commit', fields, features"
    );
    let invalid = || format!("rule {} returned an invalid reference", rule.name);
    let names = rule.score.as_ref().map(Score::features);
    let mut interned = HashMap::<Vec<String>, Arc<[Argument]>>::new();
    let mut pairs = Vec::new();
    let mut rows = sqlx::query(sqlx::AssertSqlSafe(query))
        .bind(catalog.roots())
        .persistent(false)
        .fetch(&mut *conn);
    while let Some(row) = rows
        .try_next()
        .await
        .with_context(|| format!("Run discovery rule {}", rule.name))?
    {
        ensure!(
            pairs.len() < MAX_ROWS,
            "rule {} produced more than {MAX_ROWS} candidates",
            rule.name
        );
        let left: NativeRef = row.try_get::<&str, _>("a")?.parse().with_context(invalid)?;
        let right: NativeRef = row.try_get::<&str, _>("b")?.parse().with_context(invalid)?;
        if catalog.get(&left).is_none() || catalog.get(&right).is_none() {
            continue;
        }
        ensure!(
            rule.admits(&left, &right),
            "rule {} returned {left} \u{2194} {right}, outside the namespaces it is declared between",
            rule.name
        );
        let tier = if rule.score.is_some() {
            Tier::Propose
        } else {
            row.try_get::<&str, _>("tier")?
                .parse()
                .with_context(|| format!("rule {} returned an invalid tier", rule.name))?
        };
        let features = match &names {
            Some(names) => {
                let found = row
                    .try_get::<Option<Json<BTreeMap<String, f64>>>, _>("features")
                    .with_context(|| format!("rule {} returned malformed features", rule.name))?
                    .map(|features| features.0)
                    .unwrap_or_default();
                Some(
                    names
                        .iter()
                        .map(|name| match found.get(*name) {
                            Some(value) => Ok(*value),
                            None if score::engine_feature(name) => Ok(0.0),
                            None => bail!("rule {} returned no feature {name}", rule.name),
                        })
                        .collect::<Result<Vec<_>>>()?,
                )
            }
            None => None,
        };
        let fields = row.try_get::<Vec<String>, _>("fields")?;
        let fields = match interned.get(&fields) {
            Some(fields) => fields.clone(),
            None => {
                let arguments = fields
                    .iter()
                    .map(|field| argument(rule, field.clone()))
                    .collect::<Result<Arc<[_]>>>()?;
                interned.insert(fields, arguments.clone());
                arguments
            }
        };
        pairs.push((
            Pair {
                left,
                right,
                tier,
                confidence: None,
                fields,
            },
            features,
        ));
    }
    drop(rows);
    Ok(pairs)
}

fn argument(rule: &Rule, field: String) -> Result<Argument> {
    if field.trim().is_empty() || field.chars().any(char::is_control) {
        bail!("rule {} cited an empty or invalid field", rule.name);
    }
    Ok(match field.parse::<Identifier>() {
        Ok(identifier) => Argument::Identifier(identifier),
        Err(_) => Argument::Text(field),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sqlx::Connection;
    use trakkin_mappings_source::{
        storage::{PostgresStore, index_native},
        testing::{Database, fixture, publish},
    };

    use super::*;

    #[test]
    fn title_matching_counts_distinct_items_and_preserves_prefix_evidence() -> Result<()> {
        fixture::install();
        let database = Database::start();
        let url = database.url.as_str();
        let keys = (1..=17).map(|id| format!("item:{id}")).collect::<Vec<_>>();
        for (source, films, kind, title) in [
            ("example.left", 16, "show", "North Star: Part Two"),
            ("example.right", 17, "series", "North Star"),
        ] {
            let mut store = PostgresStore::connect(url, source, &["item"])?;
            store.begin()?;
            let mut records = keys[..films]
                .iter()
                .zip(1..)
                .map(|(key, id)| {
                    let name = if id <= 8 { "At Limit" } else { "Over Limit" };
                    let film = json!({
                        "id": id, "kind": "film", "title": name, "native_title": name.to_lowercase()
                    });
                    (key.as_str(), film, json!({}))
                })
                .collect::<Vec<_>>();
            let series = json!({"id": 18, "kind": kind, "title": title, "tags": ["animation"]});
            records.push(("item:18", series, json!({})));
            publish(&mut store, &records);
            store.finish()?;
            index_native(url, source)?;
        }

        tokio::runtime::Runtime::new()?.block_on(async {
            let mut conn = PgConnection::connect(url).await?;
            let mut tx = conn.begin().await?;
            let pins = crate::catalog::pins(&mut tx, &["example.left", "example.right"]).await?;
            set_scope(&mut tx, &pins, &["video".into()]).await?;
            set_local(&mut tx, "trakkin.date_match_tags", "[]").await?;
            set_local(&mut tx, "trakkin.as_of", "2025-01-01").await?;
            let sql = format!(
                "WITH {SCOPE}, matched AS ({})
                 SELECT fields[1], (features->>'unique')::float8, (features->>'prefix')::int, count(*)
                 FROM matched GROUP BY 1, 2, 3 ORDER BY 1",
                include_str!("../../generic/match.sql")
            );
            let rows: Vec<(String, f64, i32, i64)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
                .bind(None::<&[String]>)
                .fetch_all(&mut *tx)
                .await?;
            assert_eq!(
                rows,
                [
                    ("native_title".into(), 1.0 / 8.0, 0, 64),
                    ("title_prefix".into(), 0.0, 1, 1),
                ]
            );
            Ok(())
        })
    }

    #[test]
    fn an_unlimited_rule_clears_the_previous_statement_timeout() -> Result<()> {
        let database = Database::start();
        tokio::runtime::Runtime::new()?.block_on(async {
            let mut conn = PgConnection::connect(database.url.as_str()).await?;
            let mut tx = conn.begin().await?;
            let mut rule = crate::testing::rule("match");
            for (timeout, setting) in [(Duration::from_secs(45), "45s"), (Duration::ZERO, "0")] {
                Arc::get_mut(&mut rule).unwrap().timeout = timeout;
                set_timeout(&mut tx, &rule).await?;
                let actual: String = sqlx::query_scalar("SHOW statement_timeout")
                    .fetch_one(&mut *tx)
                    .await?;
                assert_eq!(actual, setting);
            }
            Ok(())
        })
    }
}
