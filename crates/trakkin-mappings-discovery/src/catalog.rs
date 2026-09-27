use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use sqlx::PgConnection;
use trakkin_mappings_source::storage::Pins;

pub(crate) struct Catalog {
    pub items: usize,
    pub pins: Pins,
    pub classes: Vec<String>,
}

impl Catalog {
    pub async fn load(
        conn: &mut PgConnection,
        sources: &[&str],
        classes: &[String],
    ) -> Result<Self> {
        let pins = pins(conn, sources).await?;
        let mut items = 0;
        for &source in sources {
            let through = pins.revision(source).expect("pinned source");
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM ingestion.item
                 WHERE
                     source = $1
                     AND revision <= $2
                     AND (cardinality($3::text[]) = 0 OR media_class = any($3))",
            )
            .bind(source)
            .bind(through)
            .bind(classes)
            .fetch_one(&mut *conn)
            .await?;
            items += usize::try_from(count)?;
        }
        Ok(Self {
            items,
            pins,
            classes: classes.to_vec(),
        })
    }
}

async fn pins(conn: &mut PgConnection, sources: &[&str]) -> Result<Pins> {
    let rows: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT
             source,
             CASE WHEN key IS NULL THEN revision ELSE revision - 1 END AS revision,
             fingerprint
         FROM ingestion.projection_cursor WHERE source = any($1) AND NOT rebuilding",
    )
    .bind(sources)
    .fetch_all(&mut *conn)
    .await?;
    let mut revisions = BTreeMap::new();
    for (source, revision, fingerprint) in rows {
        let definition = trakkin_mappings_source::registry::definition(&source)
            .context("Unknown source projection")?;
        ensure!(
            definition.fingerprint() == fingerprint,
            "Reproject {source} before running discovery"
        );
        revisions.insert(source, revision);
    }
    let missing = sources
        .iter()
        .filter(|source| !revisions.contains_key(**source))
        .copied()
        .collect::<Vec<_>>();
    ensure!(
        missing.is_empty(),
        "sources have never been projected: {}",
        missing.join(", ")
    );
    Ok(Pins::new(revisions))
}
