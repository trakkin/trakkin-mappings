mod compact;
mod error;
mod read;
mod search;

pub use compact::Projection;
pub use error::{Error, Result};
pub use read::{Browse, BrowsePage, BrowseRow, MappingCounts, MappingCoverage};
pub use search::mapping_fields;

use sqlx::{PgPool, Postgres, QueryBuilder, Row, Transaction};
use trakkin_mappings_corpus::{Agreement, Commit, Evaluated, Location, indexed_references};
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
    pub agreement: Option<Agreement>,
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

#[derive(Clone, Debug)]
pub struct Rebuild {
    target: Commit,
    expected: Option<Commit>,
    evaluator: i32,
    generation: i64,
}

struct Pointer {
    revision: Option<Commit>,
    generation: i64,
}

impl Rebuild {
    async fn load(connection: &mut sqlx::PgConnection) -> Result<Option<Self>> {
        let row = sqlx::query("SELECT generation, target, expected, evaluator FROM corpus.rebuild")
            .fetch_optional(connection)
            .await?;
        row.map(|row| {
            Ok(Self {
                target: row.try_get::<&str, _>("target")?.parse()?,
                expected: parse_optional(row.try_get("expected")?)?,
                evaluator: row.try_get("evaluator")?,
                generation: row.try_get("generation")?,
            })
        })
        .transpose()
    }

    fn compatible(&self) -> bool {
        self.evaluator == EVALUATION_REVISION
    }

    pub fn target(&self) -> &Commit {
        &self.target
    }

    pub fn expected(&self) -> Option<&Commit> {
        self.expected.as_ref()
    }
}

impl Pointer {
    fn read(row: &sqlx::postgres::PgRow) -> Result<Self> {
        Ok(Self {
            revision: visible_revision(row)?,
            generation: row.try_get("generation")?,
        })
    }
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
        sqlx::query("SELECT pg_advisory_lock(hashtextextended('trakkin-corpus-coordinator', 0))")
            .execute(&mut *connection)
            .await?;
        Ok(connection.detach())
    }

    pub async fn try_coordinate(&self) -> Result<Option<sqlx::PgConnection>> {
        let mut connection = self.pool.acquire().await?;
        connection.close_on_drop();
        let locked: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_lock(hashtextextended('trakkin-corpus-coordinator', 0))",
        )
        .fetch_one(&mut *connection)
        .await?;
        Ok(locked.then(|| connection.detach()))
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

    async fn stage_rebuild_target(
        &self,
        instance: &str,
        target: &Commit,
        expected: Option<&Commit>,
    ) -> Result<Rebuild> {
        self.write(async |transaction| {
            let pointer = self.claim(transaction, instance).await?;
            let job = |generation| Rebuild {
                target: target.clone(),
                expected: expected.cloned(),
                evaluator: EVALUATION_REVISION,
                generation,
            };
            if pointer.revision.as_ref() != expected {
                return if pointer.revision.as_ref() == Some(target) {
                    Ok(job(pointer.generation))
                } else {
                    Err(Error::Rebuild("database revision changed before rebuild"))
                };
            }
            let generation = if let Some(staged) = Rebuild::load(transaction).await? {
                if !staged.compatible()
                    || staged.target() != target
                    || staged.expected() != expected
                {
                    return Err(Error::Conflict("another rebuild is staged".into()));
                }
                staged.generation
            } else {
                sqlx::query_scalar(
                    "INSERT INTO corpus.rebuild (target, expected, evaluator) VALUES ($1, $2, $3)
                     RETURNING generation",
                )
                .bind(target.as_str())
                .bind(expected.map(Commit::as_str))
                .bind(EVALUATION_REVISION)
                .fetch_one(&mut **transaction)
                .await?
            };
            Ok(job(generation))
        })
        .await
    }

    pub async fn staged_rebuild(&self) -> Result<Option<Rebuild>> {
        Rebuild::load(self.pool.acquire().await?.as_mut()).await
    }

    pub async fn cancel_rebuild(&self, job: &Rebuild) -> Result<()> {
        self.write(async |transaction| {
            self.lock(transaction).await?;
            self.drop_rebuild(transaction, job.generation).await
        })
        .await
    }

    async fn drop_rebuild(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        generation: i64,
    ) -> Result<()> {
        sqlx::query("DELETE FROM corpus.rebuild WHERE generation = $1")
            .bind(generation)
            .execute(&mut **transaction)
            .await?;
        Ok(())
    }

    async fn retire_batch(&self, limit: u32) -> Result<u64> {
        self.write(async |transaction| {
            let Some(pointer) = self.lock(transaction).await? else {
                return Ok(0);
            };
            let staged: Option<i64> = sqlx::query_scalar("SELECT generation FROM corpus.rebuild")
                .fetch_optional(&mut **transaction)
                .await?;
            let mut live = [Some(pointer.generation), staged]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            live.sort_unstable();
            live.dedup();
            let bounds = std::iter::once(i64::MIN)
                .chain(live)
                .chain(std::iter::once(i64::MAX))
                .collect::<Vec<_>>();
            let mut removed = 0;
            let limit = i64::from(limit.min(1024));
            for gap in bounds.windows(2) {
                if removed >= limit as u64 {
                    break;
                }
                removed += sqlx::query(
                    "WITH retired AS (
                         SELECT generation, id FROM corpus.assertion
                         WHERE generation > $1 AND generation < $2
                         ORDER BY generation, id LIMIT $3
                     )

                     DELETE FROM corpus.assertion AS a USING retired AS r
                     WHERE a.generation = r.generation AND a.id = r.id",
                )
                .bind(gap[0])
                .bind(gap[1])
                .bind(limit - removed as i64)
                .execute(&mut **transaction)
                .await?
                .rows_affected();
            }
            Ok(removed)
        })
        .await
    }

    pub async fn retire(&self) -> Result<u64> {
        let mut removed = 0;
        loop {
            match self.retire_batch(1024).await? {
                0 => return Ok(removed),
                batch => removed += batch,
            }
        }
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
                 assertion_count,
                 agreement_title,
                 agreement_url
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
                agreement: match (
                    published,
                    row.try_get("agreement_title")?,
                    row.try_get("agreement_url")?,
                ) {
                    (true, Some(title), Some(url)) => Some(Agreement { title, url }),
                    _ => None,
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
        let (revision, generation) = self.capture(&mut transaction, expected).await?;
        let assertion = sqlx::query(
            "SELECT
                 id, record_token, meaning, path, source,
                 CASE WHEN octet_length(payload) <= 8388608 THEN payload END AS payload
             FROM corpus.assertion
             WHERE generation = $1 AND id = $2",
        )
        .bind(generation)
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
    ) -> Result<(Commit, i64)> {
        let (revision, generation) = self
            .visible_snapshot(transaction)
            .await?
            .ok_or(Error::Rebuild("no compatible indexed revision"))?;
        if expected.is_some_and(|expected| expected != &revision) {
            return Err(Error::Conflict(
                "pagination revision is no longer visible".into(),
            ));
        }
        Ok((revision, generation))
    }

    async fn visible_snapshot(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
    ) -> Result<Option<(Commit, i64)>> {
        let Some(row) = sqlx::query("SELECT visible, generation, evaluator FROM corpus.state")
            .fetch_optional(&mut **transaction)
            .await?
        else {
            return Ok(None);
        };
        let pointer = Pointer::read(&row)?;
        Ok(pointer
            .revision
            .map(|revision| (revision, pointer.generation)))
    }

    async fn lock(&self, transaction: &mut Transaction<'_, Postgres>) -> Result<Option<Pointer>> {
        sqlx::query("SELECT visible, generation, evaluator FROM corpus.state FOR UPDATE")
            .fetch_optional(&mut **transaction)
            .await?
            .map(|row| Pointer::read(&row))
            .transpose()
    }

    async fn claim(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        instance: &str,
    ) -> Result<Pointer> {
        let row = sqlx::query(
            "SELECT instance, visible, generation, evaluator FROM corpus.state FOR UPDATE",
        )
        .fetch_optional(&mut **transaction)
        .await?
        .ok_or(Error::Unbound)?;
        if row.try_get::<&str, _>("instance")? != instance {
            return Err(Error::Rebuild(
                "the index is bound to another corpus instance",
            ));
        }
        Pointer::read(&row)
    }

    async fn insert<'a>(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        generation: i64,
        assertions: impl Iterator<Item = (&'a Digest, &'a Evaluated)>,
    ) -> Result<()> {
        let mut rows = Vec::new();
        for assertion in assertions {
            rows.push(assertion);
            if rows.len() == 64 {
                self.insert_batch(transaction, generation, &rows).await?;
                rows.clear();
            }
        }
        if !rows.is_empty() {
            self.insert_batch(transaction, generation, &rows).await?;
        }
        Ok(())
    }

    async fn insert_batch(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        generation: i64,
        rows: &[(&Digest, &Evaluated)],
    ) -> Result<()> {
        let mut query = QueryBuilder::new(
            "INSERT INTO corpus.assertion (generation, id, record_token, meaning, path, source, payload,
             statement, authored_statement, operator, mode, left_sources, right_sources, shapes, targets) ",
        );
        let facets: Vec<_> = rows
            .iter()
            .map(|(_, evaluated)| read::Facets::new(evaluated))
            .collect();
        query.push_values(
            rows.iter().zip(&facets),
            |mut row, ((id, evaluated), facets)| {
                let assertion = &evaluated.assertion;
                row.push_bind(generation)
                    .push_bind(id.to_string())
                    .push_bind(assertion.record.revision().to_string())
                    .push_bind(evaluated.fingerprint.to_string())
                    .push_bind(&assertion.path)
                    .push_bind(assertion.text.as_bytes())
                    .push_bind(evaluated.meaning.canonical_json())
                    .push_bind(assertion.record.canonical_statement())
                    .push_bind(assertion.record.authored_statement())
                    .push_bind(assertion.record.statement().operator.as_str())
                    .push_bind(facets.mode)
                    .push_bind(&facets.left)
                    .push_bind(&facets.right)
                    .push_bind(&facets.shapes)
                    .push_bind(&facets.targets);
            },
        );
        query.build().execute(&mut **transaction).await?;
        let mut references = Vec::new();
        for ((id, evaluated), facets) in rows.iter().zip(&facets) {
            let id = id.to_string();
            let indexed = indexed_references(&evaluated.assertion.record);
            references.extend(indexed.into_iter().map(|reference| {
                let authored = facets.roots.contains(reference);
                let whole = facets.whole.contains(reference);
                (id.clone(), reference, authored, whole)
            }));
        }
        for batch in references.chunks(1024) {
            let mut query = QueryBuilder::new(
                "INSERT INTO corpus.native_reference (generation, id, reference, reference_hash, native_key_hash, native_leaf_hash, authored, whole) ",
            );
            query.push_values(batch, |mut row, (id, reference, authored, whole)| {
                row.push_bind(generation)
                    .push_bind(id)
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
                    )
                    .push_bind(authored)
                    .push_bind(whole);
            });
            query.build().execute(&mut **transaction).await?;
        }
        read::insert_axes(generation, rows, transaction).await?;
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
