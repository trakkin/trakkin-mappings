use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use futures_util::TryStreamExt;
use sqlx::{PgConnection, Row};
use trakkin_mappings_language::{Argument, Identifier, NativeRef};

use super::{Rule, RuleSet, Tier};
use crate::{Progress, Stage, catalog::Catalog};

const MAX_ROWS: usize = 5_000_000;
const RULE_WORK_MEMORY: &str = "64MB";
const SCOPE: &str = include_str!("scope.cte");

#[derive(Clone)]
pub struct Pair {
    pub left: NativeRef,
    pub right: NativeRef,
    pub fields: Arc<[Argument]>,
    pub tier: Tier,
}

pub(crate) struct RuleRun {
    pub rule: Arc<Rule>,
    pub pairs: Vec<Pair>,
    pub elapsed: Duration,
}

pub(crate) async fn run_rules(
    conn: &mut PgConnection,
    ruleset: &RuleSet,
    catalog: &Catalog,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Vec<RuleRun>> {
    set_scope(conn, &catalog.pins, &catalog.classes).await?;
    let total = ruleset.rules.len();
    let mut runs = Vec::with_capacity(total);
    for rule in &ruleset.rules {
        progress(Progress {
            stage: Stage::Matching,
            rule: Some(rule.name.clone()),
            done: runs.len(),
            total: Some(total),
        });
        runs.push(run_rule(conn, rule.clone(), catalog).await?);
    }
    set_local(conn, "statement_timeout", "0").await?;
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

async fn set_timeout(conn: &mut PgConnection, rule: &Rule) -> Result<()> {
    set_local(
        conn,
        "statement_timeout",
        &rule.timeout.as_millis().to_string(),
    )
    .await
}

async fn set_local(conn: &mut PgConnection, name: &str, value: &str) -> Result<()> {
    sqlx::query("SELECT set_config($1, $2, true) AS setting")
        .bind(name)
        .bind(value)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn run_rule(conn: &mut PgConnection, rule: Arc<Rule>, catalog: &Catalog) -> Result<RuleRun> {
    let started = Instant::now();
    let pairs = fetch(conn, &rule, catalog).await?;
    Ok(RuleRun {
        rule,
        pairs,
        elapsed: started.elapsed(),
    })
}

async fn fetch(conn: &mut PgConnection, rule: &Rule, catalog: &Catalog) -> Result<Vec<Pair>> {
    set_timeout(conn, rule).await?;
    let sql = &rule.query;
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
    let mut interned = HashMap::<Vec<String>, Arc<[Argument]>>::new();
    let mut pairs = Vec::new();
    let mut rows = sqlx::query(sqlx::AssertSqlSafe(query))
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
        let tier = row
            .try_get::<&str, _>("tier")?
            .parse()
            .with_context(|| format!("rule {} returned an invalid tier", rule.name))?;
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
        pairs.push(Pair {
            left,
            right,
            fields,
            tier,
        });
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
    use sqlx::Connection;
    use trakkin_mappings_source::testing::Database;

    use super::*;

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
