use std::collections::BTreeMap;

use anyhow::Result;
use chrono::NaiveDate;
use trakkin_mappings_corpus::{Commit, Location};
use trakkin_mappings_source::registry::SourceDefinition;

use crate::{Change, Changelog, History};

const BATCH_SHARDS: usize = 256;

#[derive(Default)]
struct Shards {
    names: Vec<String>,
    added: Vec<i32>,
    updated: Vec<i32>,
    removed: Vec<i32>,
}

impl Changelog {
    pub async fn record_mappings(&self, location: &Location, target: &Commit) -> Result<()> {
        let history = History::open(location)?;
        let latest: Option<(NaiveDate, Option<String>, String)> =
            sqlx::query_as("SELECT day, base, target FROM changelog.day ORDER BY day DESC LIMIT 1")
                .fetch_optional(&self.pool)
                .await?;
        let latest = match latest {
            Some((_, _, recorded)) if !history.contains(&recorded, target.as_str())? => {
                sqlx::query("DELETE FROM changelog.day")
                    .execute(&self.pool)
                    .await?;
                None
            }
            latest => latest,
        };
        let recorded = latest.as_ref().map(|(_, _, target)| target.as_str());
        let first = latest.as_ref().map(|(day, ..)| *day);
        let mut previous = recorded.map(ToOwned::to_owned);
        for (day, target) in history.days(recorded, target.as_str(), first)? {
            let base = match &latest {
                Some((latest, base, _)) if *latest == day => base.clone(),
                _ => previous,
            };
            self.record_day(&history, day, base.as_deref(), &target)
                .await?;
            previous = Some(target);
        }
        Ok(())
    }

    async fn record_day(
        &self,
        history: &History,
        day: NaiveDate,
        base: Option<&str>,
        target: &str,
    ) -> Result<()> {
        let changed = history
            .changed(base, target)?
            .into_iter()
            .collect::<Vec<_>>();
        let mut mappings = BTreeMap::<&str, Shards>::new();
        for batch in changed.chunks(BATCH_SHARDS) {
            let shards = batch.iter().map(|(_, shard)| shard).collect::<Vec<_>>();
            for (((sources, name), _), changes) in batch.iter().zip(history.read(&shards)?) {
                let count = |change| {
                    changes
                        .iter()
                        .filter(|mapping| mapping.change() == Some(change))
                        .count() as i32
                };
                let (added, updated, removed) = (
                    count(Change::Added),
                    count(Change::Updated),
                    count(Change::Removed),
                );
                if added + updated + removed > 0 {
                    let shards = mappings.entry(sources).or_default();
                    shards.names.push(name.clone());
                    shards.added.push(added);
                    shards.updated.push(updated);
                    shards.removed.push(removed);
                }
            }
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM changelog.day WHERE day = $1")
            .bind(day)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO changelog.day (day, base, target) VALUES ($1, $2, $3)")
            .bind(day)
            .bind(base)
            .bind(target)
            .execute(&mut *tx)
            .await?;
        for (sources, shards) in mappings {
            let total = |counts: &[i32]| counts.iter().map(|count| i64::from(*count)).sum::<i64>();
            sqlx::query(
                "INSERT INTO changelog.mapping (
                     day,
                     sources,
                     added,
                     updated,
                     removed,
                     shards,
                     shard_added,
                     shard_updated,
                     shard_removed
                 ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(day)
            .bind(sources)
            .bind(total(&shards.added))
            .bind(total(&shards.updated))
            .bind(total(&shards.removed))
            .bind(shards.names)
            .bind(shards.added)
            .bind(shards.updated)
            .bind(shards.removed)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn record_entries(&self, source: &SourceDefinition, complete: bool) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO changelog.source (source)
             SELECT source FROM ingestion.sources WHERE source = $1
             ON CONFLICT DO NOTHING",
        )
        .bind(source.namespace)
        .execute(&mut *tx)
        .await?;
        let (base, target): (i64, i64) = sqlx::query_as(
            "SELECT greatest(c.revision, s.history_floor) AS base, s.revision AS target
             FROM changelog.source AS c
             INNER JOIN ingestion.sources AS s ON c.source = s.source
             WHERE c.source = $1
             FOR UPDATE OF c",
        )
        .bind(source.namespace)
        .fetch_optional(&mut *tx)
        .await?
        .unwrap_or_default();
        sqlx::query(
            "INSERT INTO changelog.entry AS e (
                 day, source, added, updated, removed, complete
             )
             SELECT
                 (now() AT TIME ZONE 'UTC')::date AS day,
                 $1 AS source,
                 count(*) FILTER (
                     WHERE NOT r.deleted AND coalesce(p.deleted, TRUE)
                 ) AS added,
                 count(*) FILTER (
                     WHERE NOT r.deleted AND NOT p.deleted AND r.hash <> p.hash
                 ) AS updated,
                 count(*) FILTER (WHERE r.deleted AND NOT p.deleted) AS removed,
                 $5 AS complete
             FROM ingestion.records AS r
             LEFT JOIN ingestion.record_history AS p
                 ON
                     r.source = p.source
                     AND r.key = p.key
                     AND p.revision <= $2
                     AND p.superseded > $2
             WHERE
                 r.source = $1
                 AND r.revision > $2
                 AND r.revision <= $3
                 AND r.domain = any($4)
             ON CONFLICT (day, source) DO UPDATE SET
                 added = e.added + excluded.added,
                 updated = e.updated + excluded.updated,
                 removed = e.removed + excluded.removed,
                 complete = excluded.complete",
        )
        .bind(source.namespace)
        .bind(base)
        .bind(target)
        .bind(source.root_domains().collect::<Vec<_>>())
        .bind(complete)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE changelog.source SET revision = $2 WHERE source = $1")
            .bind(source.namespace)
            .bind(target)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
