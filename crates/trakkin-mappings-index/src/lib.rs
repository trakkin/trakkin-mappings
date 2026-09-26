mod error;
mod read;
mod search;

pub use error::{Error, Result};
pub use read::{Browse, BrowsePage, BrowseRow, MappingCounts};

use sqlx::{PgPool, Postgres, QueryBuilder, Row, Transaction};
use trakkin_mappings_corpus::{Assertion, Commit, Corpus, Location, Snapshot, indexed_references};
use trakkin_mappings_language::{Digest, EVALUATION_REVISION, NativeRef};

const REFERENCE_JOIN: &str =
    "r.reference_hash = 'sha256:' || encode(sha256(convert_to(p.reference, 'UTF8')), 'hex')
    AND r.reference = p.reference";

pub struct Index {
    pool: PgPool,
}

#[derive(Debug)]
pub struct Status {
    pub instance: String,
    pub location: Location,
    pub visible: Option<Commit>,
    pub observed: Option<Commit>,
    pub observed_unix_seconds: Option<i64>,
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

    pub async fn coordinate(&self) -> Result<sqlx::PgConnection> {
        let mut connection = self.pool.acquire().await?;
        connection.close_on_drop();
        let locked: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_lock(hashtextextended('trakkin-corpus-coordinator', 0))",
        )
        .fetch_one(&mut *connection)
        .await?;
        if !locked {
            return Err(Error::Conflict("another corpus indexer is active".into()));
        }
        Ok(connection.detach())
    }

    async fn write<T>(
        &self,
        operation: impl AsyncFnOnce(&mut Transaction<'_, Postgres>) -> Result<T>,
    ) -> Result<T> {
        let mut tx = self.pool.begin().await?;
        let result = operation(&mut tx).await;
        // A synchronous caller may stop driving the runtime as soon as we return.
        if result.is_ok() {
            tx.commit().await?;
        } else {
            tx.rollback().await?;
        }
        result
    }

    pub async fn bind(&self, instance: &str, location: &Location, rebind: bool) -> Result<()> {
        self.write(async |transaction| {
            sqlx::query(
                "INSERT INTO corpus.state (instance, repository, branch, evaluator)
                 VALUES ($1, $2, $3, $4) ON CONFLICT (singleton) DO NOTHING",
            )
            .bind(instance)
            .bind(location.repository())
            .bind(location.branch())
            .bind(EVALUATION_REVISION)
            .execute(&mut **transaction)
            .await?;
            let row =
                sqlx::query("SELECT instance, repository, branch FROM corpus.state FOR UPDATE")
                    .fetch_one(&mut **transaction)
                    .await?;
            if row.try_get::<&str, _>("instance")? != instance {
                return Err(Error::Rebuild(
                    "the index is bound to another corpus instance",
                ));
            }
            let recorded = recorded_location(&row)?;
            if &recorded != location {
                if !rebind {
                    return Err(Error::Relocated {
                        recorded,
                        requested: location.clone(),
                    });
                }
                sqlx::query("UPDATE corpus.state SET repository = $1, branch = $2")
                    .bind(location.repository())
                    .bind(location.branch())
                    .execute(&mut **transaction)
                    .await?;
            }
            Ok(())
        })
        .await
    }

    pub async fn observe(&self, instance: &str, head: &Commit) -> Result<()> {
        self.write(async |transaction| {
            self.claim(transaction, instance).await?;
            sqlx::query(
                "UPDATE corpus.state SET observed = $1, observed_at = clock_timestamp()
                 WHERE
                     observed IS DISTINCT FROM $1
                     OR observed_at < clock_timestamp() - interval '1 minute'",
            )
            .bind(head.as_str())
            .execute(&mut **transaction)
            .await?;
            Ok(())
        })
        .await
    }

    pub async fn refresh(&self, corpus: &mut Corpus, rebuild: bool) -> Result<Status> {
        let visible = self.status().await?.and_then(|status| status.visible);
        let base = match &visible {
            Some(visible) if !rebuild => corpus.resume(visible).map(Some),
            _ => corpus.refresh().map(|_| None),
        };
        if let Some((observed, _)) = corpus.observed() {
            self.observe(corpus.instance(), observed).await?;
        }
        let base = base?;
        let next = corpus.visible().expect("the corpus was loaded");
        self.publish(base.as_deref(), &next).await?;
        self.status().await?.ok_or(Error::Unbound)
    }

    pub async fn publish(&self, base: Option<&Snapshot>, next: &Snapshot) -> Result<()> {
        self.write(async |transaction| {
            let visible = self.claim(transaction, &next.manifest().instance).await?;
            if let Some(base) = base {
                if visible.as_ref() != Some(base.commit()) {
                    return Err(Error::Conflict("the visible revision changed".into()));
                }
                let changed: Vec<_> = next.changed_since(base).collect();
                for ids in changed.chunks(1024) {
                    let ids: Vec<_> = ids.iter().map(ToString::to_string).collect();
                    sqlx::query("DELETE FROM corpus.assertion WHERE id = any($1)")
                        .bind(ids)
                        .execute(&mut **transaction)
                        .await?;
                }
                let changed = changed
                    .into_iter()
                    .filter_map(|id| Some((id, next.get(id)?)));
                self.insert(transaction, changed).await?;
            } else {
                sqlx::query("DELETE FROM corpus.assertion")
                    .execute(&mut **transaction)
                    .await?;
                self.insert(transaction, next.assertions(None, usize::MAX))
                    .await?;
            }
            sqlx::query(
                "WITH mapped AS (
                     SELECT DISTINCT id, unnest(left_sources || right_sources) AS source
                     FROM corpus.assertion
                 ),

                 counts AS (
                     SELECT source, count(*) AS mappings FROM mapped GROUP BY source
                 )

                 UPDATE corpus.state SET
                     visible = $1,
                     evaluator = $2,
                     assertion_count = (SELECT count(*) FROM corpus.assertion),
                     source_counts = (
                         SELECT coalesce(jsonb_object_agg(source, mappings), '{}') FROM counts
                     )",
            )
            .bind(next.commit().as_str())
            .bind(EVALUATION_REVISION)
            .execute(&mut **transaction)
            .await?;
            Ok(())
        })
        .await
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
        let row = sqlx::query(
            "SELECT
                 instance,
                 repository,
                 branch,
                 evaluator,
                 visible,
                 observed,
                 extract(EPOCH FROM observed_at)::bigint AS observed_at,
                 assertion_count
             FROM corpus.state",
        )
        .fetch_optional(connection)
        .await?;
        row.map(|row| {
            let visible = visible_revision(&row)?;
            let published = visible.is_some();
            Ok(Status {
                instance: row.try_get("instance")?,
                location: recorded_location(&row)?,
                visible,
                observed: parse_optional(row.try_get("observed")?)?,
                observed_unix_seconds: row.try_get("observed_at")?,
                assertion_count: if published {
                    row.try_get("assertion_count")?
                } else {
                    0
                },
            })
        })
        .transpose()
    }

    pub async fn get(
        &self,
        id: &Digest,
        expected: Option<&Commit>,
    ) -> Result<(Commit, Option<IndexedAssertion>)> {
        let mut transaction = self.read_transaction().await?;
        let revision = self.capture(&mut transaction, expected).await?;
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

    async fn capture(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        expected: Option<&Commit>,
    ) -> Result<Commit> {
        let revision = self
            .visible_snapshot(transaction)
            .await?
            .ok_or(Error::Rebuild("no compatible indexed revision"))?;
        if expected.is_some_and(|expected| expected != &revision) {
            return Err(Error::Conflict(
                "pagination revision is no longer visible".into(),
            ));
        }
        Ok(revision)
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

    async fn claim(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        instance: &str,
    ) -> Result<Option<Commit>> {
        let row = sqlx::query("SELECT instance, visible, evaluator FROM corpus.state FOR UPDATE")
            .fetch_optional(&mut **transaction)
            .await?
            .ok_or(Error::Unbound)?;
        if row.try_get::<&str, _>("instance")? != instance {
            return Err(Error::Rebuild(
                "the index is bound to another corpus instance",
            ));
        }
        visible_revision(&row)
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
            "INSERT INTO corpus.assertion (id, record_token, meaning, path, source, payload,
             statement, authored_statement, operator, mode, left_sources, right_sources, shapes) ",
        );
        let meanings: Vec<_> = rows
            .iter()
            .map(|(_, assertion)| assertion.evaluated())
            .collect();
        query.push_values(
            rows.iter().zip(&meanings),
            |mut row, ((id, assertion), meaning)| {
                let statement = assertion.record.statement();
                let facets = read::Facets::new(statement, meaning);
                row.push_bind(id.to_string())
                    .push_bind(assertion.record.revision().to_string())
                    .push_bind(meaning.fingerprint().to_string())
                    .push_bind(&assertion.path)
                    .push_bind(assertion.text.as_bytes())
                    .push_bind(meaning.canonical_json())
                    .push_bind(assertion.record.canonical_statement())
                    .push_bind(assertion.record.authored_statement())
                    .push_bind(statement.operator.as_str())
                    .push_bind(facets.mode)
                    .push_bind(facets.left)
                    .push_bind(facets.right)
                    .push_bind(facets.shapes);
            },
        );
        query.build().execute(&mut **transaction).await?;
        let mut references = Vec::new();
        for (id, assertion) in rows {
            let id = id.to_string();
            let indexed = indexed_references(&assertion.record);
            references.extend(indexed.into_iter().map(|reference| (id.clone(), reference)));
        }
        for batch in references.chunks(1024) {
            let mut query = QueryBuilder::new(
                "INSERT INTO corpus.native_reference (id, reference, reference_hash, native_key_hash, native_leaf_hash) ",
            );
            query.push_values(batch, |mut row, (id, reference)| {
                row.push_bind(id)
                    .push_bind(reference.as_str())
                    .push_bind(reference_hash(reference))
                    .push_bind(Digest::of_bytes(reference.opaque().as_bytes()).to_string())
                    .push_bind(
                        Digest::of_bytes(
                            reference
                                .opaque()
                                .rsplit('/')
                                .next()
                                .unwrap_or(reference.opaque())
                                .as_bytes(),
                        )
                        .to_string(),
                    );
            });
            query.build().execute(&mut **transaction).await?;
        }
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

fn recorded_location(row: &sqlx::postgres::PgRow) -> Result<Location> {
    Ok(Location::recorded(
        row.try_get("repository")?,
        row.try_get("branch")?,
    ))
}

fn visible_revision(row: &sqlx::postgres::PgRow) -> Result<Option<Commit>> {
    if row.try_get::<i32, _>("evaluator")? != EVALUATION_REVISION {
        return Ok(None);
    }
    parse_optional(row.try_get("visible")?)
}

fn parse_optional(value: Option<String>) -> Result<Option<Commit>> {
    Ok(value.map(|value| value.parse()).transpose()?)
}

fn indexed_digest(value: String) -> Result<Digest> {
    value
        .try_into()
        .map_err(|_| Error::Rebuild("malformed indexed digest"))
}

fn reference_hash(reference: &NativeRef) -> String {
    Digest::of_bytes(reference.as_str().as_bytes()).to_string()
}
