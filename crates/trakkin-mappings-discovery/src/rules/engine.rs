use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use futures_util::TryStreamExt;
use serde::Serialize;
use sqlx::{PgConnection, Row};
use trakkin_mappings_language::NativeRef;

use super::{Rule, Tier};
use crate::{Progress, Stage, catalog::Catalog};

const RULE_WORK_MEMORY: &str = "64MB";
const SCOPE: &str = include_str!("scope.cte");

#[derive(Clone, Serialize)]
pub struct Pair {
    pub left: NativeRef,
    pub right: NativeRef,
    pub fields: Vec<String>,
    pub tier: Tier,
}

pub(crate) struct RuleRun {
    pub rule: Rule,
    pub pairs: Vec<Pair>,
    pub elapsed: Duration,
}

pub(crate) async fn run_rules(
    conn: &mut PgConnection,
    catalog: &Catalog,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Vec<RuleRun>> {
    set_scope(conn, &catalog.pins, &catalog.classes).await?;
    let rules = Rule::all();
    let total = rules.len();
    let mut runs = Vec::with_capacity(total);
    for rule in rules {
        progress(Progress {
            stage: Stage::Matching,
            rule: Some(rule.name.clone()),
            done: runs.len(),
            total: Some(total),
        });
        runs.push(run_rule(conn, rule).await?);
    }
    Ok(runs)
}

async fn set_scope(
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

async fn set_local(conn: &mut PgConnection, name: &str, value: &str) -> Result<()> {
    sqlx::query("SELECT set_config($1, $2, true) AS setting")
        .bind(name)
        .bind(value)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn run_rule(conn: &mut PgConnection, rule: Rule) -> Result<RuleRun> {
    let started = Instant::now();
    let pairs = fetch(conn, &rule).await?;
    Ok(RuleRun {
        rule,
        pairs,
        elapsed: started.elapsed(),
    })
}

async fn fetch(conn: &mut PgConnection, rule: &Rule) -> Result<Vec<Pair>> {
    let sql = rule.query;
    let query = format!(
        "WITH {SCOPE}, rule AS ({sql})
         SELECT DISTINCT ON (a, b) a, b, fields, tier
         FROM (
             SELECT
                 least(left_ref, right_ref) AS a,
                 greatest(left_ref, right_ref) AS b,
                 coalesce(fields, '{{}}')::text[] AS fields,
                 tier::text AS tier
             FROM rule
             WHERE left_ref <> right_ref
         ) AS oriented
         ORDER BY a, b, tier IS DISTINCT FROM 'commit', fields"
    );
    let invalid = || format!("rule {} returned an invalid reference", rule.name);
    let mut pairs = Vec::new();
    let mut rows = sqlx::query(sqlx::AssertSqlSafe(query))
        .persistent(false)
        .fetch(&mut *conn);
    while let Some(row) = rows
        .try_next()
        .await
        .with_context(|| format!("Run discovery rule {}", rule.name))?
    {
        pairs.push(Pair {
            left: row.try_get::<&str, _>("a")?.parse().with_context(invalid)?,
            right: row.try_get::<&str, _>("b")?.parse().with_context(invalid)?,
            fields: row.try_get("fields")?,
            tier: row
                .try_get::<&str, _>("tier")?
                .parse()
                .with_context(|| format!("rule {} returned an invalid tier", rule.name))?,
        });
    }
    Ok(pairs)
}
