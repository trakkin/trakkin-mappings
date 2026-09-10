mod error;
#[cfg(feature = "testing")]
pub mod testing;

pub use error::{Error, Result};

use sqlx::{PgPool, Postgres, QueryBuilder, Row, Transaction};
use trakkin_mappings_corpus::{Assertion, Commit, Snapshot};
use trakkin_mappings_language::{Digest, EVALUATION_REVISION};

pub struct Index {
    pool: PgPool,
}

#[derive(Debug)]
pub struct Status {
    pub instance: String,
    pub visible: Option<Commit>,
    pub assertion_count: i64,
}

#[derive(Debug, serde::Serialize)]
pub struct IndexedAssertion {
    pub id: Digest,
    pub record_token: Digest,
    pub meaning: Digest,
    pub path: String,
    pub source: String,
    pub payload: String,
}

impl Index {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn install(pool: &PgPool) -> Result<()> {
        sqlx::migrate!().run(pool).await?;
        Ok(())
    }

    pub async fn publish(&self, snapshot: &Snapshot) -> Result<()> {
        let mut transaction = self.pool.begin().await?;
        sqlx::query("DELETE FROM corpus.assertion")
            .execute(&mut *transaction)
            .await?;
        self.insert(&mut transaction, snapshot.assertions(None, usize::MAX))
            .await?;
        sqlx::query(
            "INSERT INTO corpus.state (instance, evaluator, visible, assertion_count)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (singleton) DO UPDATE SET
                 instance = excluded.instance,
                 evaluator = excluded.evaluator,
                 visible = excluded.visible,
                 assertion_count = excluded.assertion_count",
        )
        .bind(&snapshot.manifest().instance)
        .bind(EVALUATION_REVISION)
        .bind(snapshot.commit().as_str())
        .bind(snapshot.len() as i64)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(())
    }

    pub async fn status(&self) -> Result<Option<Status>> {
        self.read_status(self.pool.acquire().await?.as_mut()).await
    }

    async fn read_transaction(&self) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '4s'")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    async fn read_status(&self, connection: &mut sqlx::PgConnection) -> Result<Option<Status>> {
        let row =
            sqlx::query("SELECT instance, evaluator, visible, assertion_count FROM corpus.state")
                .fetch_optional(connection)
                .await?;
        row.map(|row| {
            let visible = visible_revision(&row)?;
            let published = visible.is_some();
            Ok(Status {
                instance: row.try_get("instance")?,
                visible,
                assertion_count: if published {
                    row.try_get("assertion_count")?
                } else {
                    0
                },
            })
        })
        .transpose()
    }

    pub async fn get(&self, id: &Digest) -> Result<(Commit, Option<IndexedAssertion>)> {
        let mut transaction = self.read_transaction().await?;
        let revision = self
            .visible_snapshot(&mut transaction)
            .await?
            .ok_or(Error::Rebuild("no compatible indexed revision"))?;
        let assertion = sqlx::query(
            "SELECT
                 id, record_token, meaning, path, source,
                 CASE WHEN octet_length(payload) <= 8388608 THEN payload END AS payload
             FROM corpus.assertion
             WHERE id = $1",
        )
        .bind(id.to_string())
        .fetch_optional(&mut *transaction)
        .await?
        .map(decode)
        .transpose()?;
        transaction.commit().await?;
        Ok((revision, assertion))
    }

    async fn visible_snapshot(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
    ) -> Result<Option<Commit>> {
        let row = sqlx::query("SELECT visible, evaluator FROM corpus.state")
            .fetch_optional(&mut **transaction)
            .await?;
        row.map_or(Ok(None), |row| visible_revision(&row))
    }

    async fn insert<'a>(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        assertions: impl Iterator<Item = (&'a Digest, Assertion)>,
    ) -> Result<()> {
        let mut rows = Vec::new();
        for assertion in assertions {
            rows.push(assertion);
            if rows.len() == 64 {
                self.insert_batch(transaction, &rows).await?;
                rows.clear();
            }
        }
        if !rows.is_empty() {
            self.insert_batch(transaction, &rows).await?;
        }
        Ok(())
    }

    async fn insert_batch(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        rows: &[(&Digest, Assertion)],
    ) -> Result<()> {
        let mut query = QueryBuilder::new(
            "INSERT INTO corpus.assertion (id, record_token, meaning, path, source, payload) ",
        );
        query.push_values(rows, |mut row, (id, assertion)| {
            let meaning = assertion.evaluated();
            row.push_bind(id.to_string())
                .push_bind(assertion.record.revision().to_string())
                .push_bind(meaning.fingerprint().to_string())
                .push_bind(&assertion.path)
                .push_bind(assertion.text.as_bytes())
                .push_bind(meaning.canonical_json());
        });
        query.build().execute(&mut **transaction).await?;
        Ok(())
    }
}

fn record_source(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| Error::Rebuild("malformed record bytes in index"))
}

fn decode(row: sqlx::postgres::PgRow) -> Result<IndexedAssertion> {
    let digest = |column| -> Result<Digest> {
        row.try_get::<&str, _>(column)?
            .parse()
            .map_err(|_| Error::Rebuild("malformed digest in database index"))
    };
    Ok(IndexedAssertion {
        id: digest("id")?,
        record_token: digest("record_token")?,
        meaning: digest("meaning")?,
        path: row.try_get("path")?,
        source: record_source(row.try_get("source")?)?,
        payload: row
            .try_get::<Option<String>, _>("payload")?
            .ok_or(Error::Limit("assertion detail payload bytes"))?,
    })
}

fn visible_revision(row: &sqlx::postgres::PgRow) -> Result<Option<Commit>> {
    if row.try_get::<i32, _>("evaluator")? != EVALUATION_REVISION {
        return Ok(None);
    }
    Ok(Some(row.try_get::<&str, _>("visible")?.parse()?))
}
