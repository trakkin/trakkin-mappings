use serde::{Serialize, de::DeserializeOwned};
use sqlx::{Postgres, QueryBuilder, Transaction, types::Json};
use trakkin_mappings_language::{Digest, NativeRef};
use trakkin_mappings_source::storage::search::Search;

use super::{Index, indexed_digest};
use crate::{Error, Result};

/// Two entries mapped by some of their positions, with others left over on both sides.
#[derive(Debug)]
pub struct PartlyMapped<T> {
    pub left: NativeRef,
    pub right: NativeRef,
    pub version: Digest,
    pub details: T,
}

#[derive(Debug)]
pub struct Page<T> {
    pub pairs: Vec<PartlyMapped<T>>,
    pub total: i64,
    pub next: Option<u32>,
}

impl Index {
    pub async fn pairs_mapped_by_position(&self) -> Result<Vec<[NativeRef; 2]>> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT l.reference AS left_reference, r.reference AS right_reference
             FROM corpus.assertion a
             JOIN corpus.native_reference l
                 ON (l.generation, l.id) = (a.generation, a.id)
             JOIN corpus.native_reference r
                 ON (r.generation, r.id) = (a.generation, a.id)
             WHERE
                 a.generation = (
                     SELECT generation FROM corpus.state WHERE visible IS NOT NULL
                 )
                 AND strpos(a.statement, ' :: ') > 0
                 AND r.mapped_sources IS NOT NULL
                 AND split_part(r.reference, '://', 1) = any(l.mapped_sources)
                 AND l.reference < r.reference
             ORDER BY l.reference, r.reference",
        )
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(left, right)| Ok([native(left)?, native(right)?]))
            .collect()
    }

    pub async fn replace_partly_mapped<T: Serialize>(
        &self,
        pairs: &[PartlyMapped<T>],
    ) -> Result<()> {
        self.write(async |transaction| {
            sqlx::query("DELETE FROM corpus.partly_mapped")
                .execute(&mut **transaction)
                .await?;
            for batch in pairs.chunks(1024) {
                QueryBuilder::<Postgres>::new(
                    "INSERT INTO corpus.partly_mapped (
                         left_reference, right_reference, version, details
                     ) ",
                )
                .push_values(batch, |mut row, pair| {
                    row.push_bind(pair.left.as_str())
                        .push_bind(pair.right.as_str())
                        .push_bind(pair.version.to_string())
                        .push_bind(Json(&pair.details));
                })
                .build()
                .execute(&mut **transaction)
                .await?;
            }
            Ok(())
        })
        .await
    }

    /// Lists the pairs with the newest entries first.
    pub async fn partly_mapped<T: DeserializeOwned + Send + Unpin + 'static>(
        &self,
        search: &Search<'_>,
        visibility: impl FnOnce(&mut QueryBuilder<Postgres>),
        start: u32,
        size: u32,
    ) -> Result<Page<T>> {
        let mut transaction = self.read_transaction().await?;
        let mut sql = QueryBuilder::new(
            "SELECT
                 pair.left_reference, pair.right_reference, pair.version, pair.details,
                 count(*) OVER () AS total
             FROM corpus.partly_mapped pair
             LEFT JOIN ingestion.native_projection l ON l.reference = pair.left_reference
             LEFT JOIN ingestion.native_projection r ON r.reference = pair.right_reference
             WHERE TRUE",
        );
        visibility(&mut sql);
        search.push_pair(&mut sql, ["pair.left_reference", "pair.right_reference"]);
        sql.push(
            " ORDER BY greatest(l.first_date, r.first_date) DESC NULLS LAST,
                 pair.left_reference, pair.right_reference
             LIMIT ",
        )
        .push(size)
        .push(" OFFSET ")
        .push(start);
        let rows: Vec<(String, String, String, Json<T>, i64)> = sql
            .build_query_as()
            .persistent(false)
            .fetch_all(&mut *transaction)
            .await?;
        transaction.commit().await?;
        let total = rows.first().map_or(0, |row| row.4);
        let end = start + rows.len() as u32;
        let pairs = rows
            .into_iter()
            .map(|(left, right, version, Json(details), _)| {
                Ok(PartlyMapped {
                    left: native(left)?,
                    right: native(right)?,
                    version: indexed_digest(version)?,
                    details,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Page {
            pairs,
            total,
            next: (i64::from(end) < total).then_some(end),
        })
    }
}

/// Removes the pairs of entries whose mappings change, because other positions may be left over.
pub(crate) async fn forget_changed_pairs(
    transaction: &mut Transaction<'_, Postgres>,
    generation: i64,
    ids: &[String],
) -> Result<()> {
    sqlx::query(
        "WITH changed AS (
             SELECT DISTINCT reference FROM corpus.native_reference
             WHERE generation = $1 AND id = ANY($2)
         )

         DELETE FROM corpus.partly_mapped
         WHERE
             left_reference IN (SELECT reference FROM changed)
             OR right_reference IN (SELECT reference FROM changed)",
    )
    .bind(generation)
    .bind(ids)
    .execute(&mut **transaction)
    .await?;
    Ok(())
}

fn native(reference: String) -> Result<NativeRef> {
    reference
        .try_into()
        .map_err(|_| Error::Rebuild("malformed indexed reference"))
}
